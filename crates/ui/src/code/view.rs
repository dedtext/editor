//! The view of a text that lays out only the lines on screen.
//!
//! A block of a file, such as a notebook's cell, is as tall as its lines and scrolls with the page.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ops::Range;
use std::sync::Arc;

mod rows;

use rows::{BandEnd, ChangedRow, Chip, RowParts, Rows};

use crate::Theme;
use crate::code::Explanation;
use egui::epaint::{RectShape, StrokeKind};
use egui::text::{ByteIndex, CCursor, LayoutJob};
use egui::text_selection::text_cursor_state::{
    ccursor_next_word, ccursor_previous_word, cursor_rect, is_word_char,
};
use egui::{
    Align, Color32, CursorIcon, Event, FontId, Galley, Id, ImeEvent, Key, Modifiers, Painter,
    PointerButton, Popup, Pos2, Rect, Sense, Shape, Stroke, Ui, pos2, vec2,
};
use lex::lines::{Side, byte_at, indents, sides};
use ropey::Rope;

use super::color::{self, Css, Form, Literal, Styles, Vars, mix};
use super::complete::CompletionCause;
use super::context::Pick;
use super::inlay;
use super::scrollbar::Scrollbar;
use super::{
    Change, CodeEditor, CodeResponse, Edits, Fences, Lang, LineKey, LongLines, Mark, Meaning,
    Severity, Token, caret, colored, diagnostic_marks, face, find, gutter, inset, key, numbered,
    put, severity_color,
};
use crate::card::Card;
use crate::change_mark;
use crate::theme::{self, CODE, HINT, theme};
use egui::ecolor::HsvaGamma;

/// The colored runs of a range of the text.
pub trait Runs {
    /// The runs that overlap `bytes` of `text` in drawing order.
    fn runs(&self, text: &Rope, bytes: Range<usize>) -> Vec<(Range<usize>, Token)>;

    /// Whether the runs of the last call are final.
    fn settled(&self) -> bool {
        true
    }
}

/// No runs, for a plain text.
impl Runs for () {
    fn runs(&self, _: &Rope, _: Range<usize>) -> Vec<(Range<usize>, Token)> {
        Vec::new()
    }
}

/// [`Lexing`] keeps the state that every `SPAN`th line starts in.
const SPAN: usize = 256;

/// The most lines that one call lexes above the lines to color.
///
/// It is a count rather than a time, so that a text colors the same on every machine. A string or comment that opens
/// further above colors wrongly until later frames lex down to its start.
const REACH: usize = 1 << 13;

/// The runs of a language that `lex` colors.
#[derive(Default)]
pub struct Lexing {
    lang: Option<Lang>,
    fences: Fences,
    /// The state that every `SPAN`th line starts in.
    states: RefCell<Vec<lex::LineState>>,
    recent: RefCell<Recent>,
    /// Whether the last call started the lines that it colored in code.
    guessed: Cell<bool>,
}

/// The most spans that [`Recent`] keeps.
const RECENT: usize = 4;

/// The most tokens that [`Recent`] keeps, except that it keeps every token of the line lexed last.
const TOKENS: usize = 1 << 17;

/// The part of a line that was lexed.
struct LexedPart {
    bytes: Range<usize>,
    /// The tokens by their bytes in the text.
    tokens: Vec<(Range<usize>, Token)>,
    next: lex::LineState,
}

/// The states and tokens of the lines last lexed, for one instance of the text.
#[derive(Default)]
struct Recent {
    text: Option<Rope>,
    /// Each span's number and the states of its first lines.
    ///
    /// The span used last is at the end.
    spans: Vec<(usize, Vec<lex::LineState>)>,
    /// The parts of lines in the order that they were lexed.
    parts: VecDeque<LexedPart>,
    /// The count of the tokens in `parts`.
    token_count: usize,
}

impl Recent {
    /// Forgets the states unless they are those of `text`.
    fn follow(&mut self, text: &Rope) {
        if !self.text.as_ref().is_some_and(|lexed| lexed.is_instance(text)) {
            *self = Recent { text: Some(text.clone()), ..Recent::default() };
        }
    }

    /// Finds the last line up to `line` in its span that has a state.
    fn nearest(&mut self, line: usize) -> Option<(usize, lex::LineState)> {
        let at = self.spans.iter().position(|(span, _)| *span == line / SPAN)?;
        self.spans[at..].rotate_left(1);
        let (span, states) = self.spans.last()?;
        let within = (line % SPAN).min(states.len() - 1);
        Some((span * SPAN + within, states[within]))
    }

    /// Keeps `part` and drops the oldest parts past [`TOKENS`].
    fn keep_part(&mut self, part: LexedPart) {
        self.token_count += part.tokens.len();
        self.parts.push_back(part);
        while self.token_count > TOKENS && self.parts.len() > 1 {
            let oldest = self.parts.pop_front();
            self.token_count -= oldest.map_or(0, |part| part.tokens.len());
        }
    }

    /// Keeps the `state` that `line` starts in where the line before it has one or `line` starts a span.
    fn keep(&mut self, line: usize, state: lex::LineState) {
        let (span, within) = (line / SPAN, line % SPAN);
        match self.spans.iter_mut().find(|(number, _)| *number == span) {
            Some((_, states)) if states.len() == within => states.push(state),
            None if within == 0 => {
                if self.spans.len() == RECENT {
                    self.spans.remove(0);
                }
                self.spans.push((span, vec![state]));
            }
            _ => {}
        }
    }
}

impl Lexing {
    pub fn new(lang: Option<Lang>, fences: Fences) -> Lexing {
        Lexing { lang, fences, ..Lexing::default() }
    }

    /// Forgets the states of the lines after `line`.
    pub fn edited(&mut self, line: usize) {
        self.states.get_mut().truncate(line / SPAN + 1);
        *self.recent.get_mut() = Recent::default();
    }
}

impl Runs for Lexing {
    fn runs(&self, text: &Rope, bytes: Range<usize>) -> Vec<(Range<usize>, Token)> {
        let Some(lang) = self.lang else { return Vec::new() };
        let (states, mut runs) = (&mut *self.states.borrow_mut(), Vec::new());
        if states.is_empty() {
            states.push(lex::LineState::default());
        }
        let (mut lexed, mut copied) = (Vec::new(), String::new());
        let (first, last) = (text.byte_to_line(bytes.start), text.byte_to_line(bytes.end));
        let recent = &mut *self.recent.borrow_mut();
        recent.follow(text);
        let (mut line, mut state) = recent.nearest(first).unwrap_or_else(|| {
            let span = (first / SPAN).min(states.len() - 1);
            recent.keep(span * SPAN, states[span]);
            (span * SPAN, states[span])
        });
        // `known` is whether `state` follows from the first line, rather than from a start in code.
        let (mut known, reach) = (true, line + REACH);
        while line <= last {
            // It skips ahead only at the line of a kept state, so that every state lexed before the skip is kept.
            if known && line < first && line.is_multiple_of(SPAN) && line >= reach {
                (line, state, known) = (first, lex::LineState::default(), false);
            }
            let (begins, ends) = (text.line_to_byte(line), text.line_to_byte(line + 1));
            let long = ends - begins > LONG;
            let (at, till, from) = match long {
                // A long line above the span drawn is not lexed, and leaves the next line in code.
                true if line < first => (begins, begins, lex::LineState::default()),
                // Any other long line is lexed only near the span drawn, in code where that starts inside the line.
                true => {
                    // It starts and ends at cuts, which move with the text, so that typing before the span does not
                    // change where the text after it starts to be lexed.
                    let end = end(text, line);
                    let cut = |byte: usize| paragraph_bytes(text, begins, end, byte);
                    let mut at = cut(bytes.start.saturating_sub(MARGIN).max(begins)).start;
                    // The text after a mark that ends a statement, a block or a tag is rarely inside a string.
                    if at > begins {
                        let mut before = text.bytes_at(at).take(bytes.start - at);
                        at += before.position(|b| b";{}>".contains(&b)).map_or(0, |mark| mark + 1);
                    }
                    let till = match bytes.end + MARGIN < end {
                        true => cut(bytes.end + MARGIN).end,
                        false => ends,
                    };
                    (at, till, if at == begins { state } else { lex::LineState::default() })
                }
                false => (begins, ends, state),
            };
            // An empty part is no line of its own, since the next line may start at the same byte.
            let shown = line >= first && known && at < till;
            let part = recent.parts.iter().rev().find(|part| shown && part.bytes == (at..till));
            let next = if let Some(part) = part {
                runs.extend(touching(&part.tokens, &bytes));
                part.next
            } else {
                // A line inside one chunk of the rope is lexed where it is, and one that crosses chunks is copied.
                let slice = text.byte_slice(at..till);
                let line_text = slice.as_str().unwrap_or_else(|| {
                    copied.clear();
                    slice.chunks().for_each(|chunk| copied.push_str(chunk));
                    &copied
                });
                let line_text = line_text.trim_end_matches('\n');
                let next = lex::line_into(lang, self.fences, from, line_text, &mut lexed);
                if line >= first {
                    let tokens =
                        lexed.drain(..).map(|(r, token)| (r.start + at..r.end + at, token));
                    let tokens: Vec<_> = tokens.collect();
                    runs.extend(touching(&tokens, &bytes));
                    if shown {
                        recent.keep_part(LexedPart { bytes: at..till, tokens, next });
                    }
                }
                next
            };
            // A long line lexed only in part leaves the next line in code.
            state = if till == ends { next } else { lex::LineState::default() };
            line += 1;
            if known && line == states.len() * SPAN {
                states.push(state);
            }
            if known {
                // A later call starts the line after a long one in code, wherever this call's span ends.
                let start = match line.is_multiple_of(SPAN) {
                    true => states[line / SPAN],
                    false if long => lex::LineState::default(),
                    false => state,
                };
                recent.keep(line, start);
            }
        }
        self.guessed.set(!known);
        runs
    }

    fn settled(&self) -> bool {
        !self.guessed.get()
    }
}

/// Selects the `tokens` that overlap `bytes`.
fn touching<'t>(
    tokens: &'t [(Range<usize>, Token)],
    bytes: &'t Range<usize>,
) -> impl Iterator<Item = (Range<usize>, Token)> + 't {
    tokens.iter().filter(|(r, _)| r.start < bytes.end && bytes.start < r.end).cloned()
}

/// The bytes of a line past which only those near the span drawn are lexed.
const LONG: usize = 1 << 16;

/// The bytes either side of the drawn span over which a long line is lexed.
const MARGIN: usize = 4096;

/// The ranges before a span that [`overlapping`] looks back through.
const BEHIND: usize = 64;

/// Selects the ranges of `sorted`, sorted by start, that overlap or touch `span`.
pub(super) fn overlapping<T>(
    sorted: &[(Range<usize>, T)],
    span: Range<usize>,
) -> impl Iterator<Item = &(Range<usize>, T)> {
    let end = sorted.partition_point(|(range, _)| range.start <= span.end);
    let from = sorted[..end].partition_point(|(range, _)| range.start < span.start);
    sorted[from.saturating_sub(BEHIND)..end].iter().filter(move |(r, _)| r.end >= span.start)
}

/// The bytes between the default cuts of a line.
///
/// A paragraph can be longer than `GRID`, since a grid cut is skipped where the text cuts the `GRID` bytes before.
const GRID: usize = 4096;

/// A line is cut where the preceding bytes hash to a multiple of `ODDS`.
///
/// It does not cut where one of the `GAP` bytes before the start hashes so too.
const ODDS: u64 = 256;
const GAP: usize = 64;

/// The bytes of the longest line that is never cut.
const WHOLE: usize = 1024;

/// Locates the paragraph around byte `here` in the line from byte `start` to `end`.
///
/// Its text places the cuts, and the start of each [`GRID`] bytes from `start` cuts where the bytes before do not.
/// A short first look suffices for a paragraph of at most [`GRID`] bytes, since a grid cut cannot fall inside one.
pub(super) fn paragraph_bytes(text: &Rope, start: usize, end: usize, here: usize) -> Range<usize> {
    if end - start <= WHOLE {
        return start..end;
    }
    let mix = |b: u8| (u64::from(b) + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(29);
    for reach in [GRID / 4, 2 * GRID] {
        let from = here.saturating_sub(reach + GAP + 32).max(start);
        let bytes: Vec<u8> = text.bytes_at(from).take((here + reach + 1).min(end) - from).collect();
        let (mut hash, mut hit, mut cuts) = (0u64, None, Vec::new());
        for (i, b) in bytes.iter().enumerate() {
            let out = i.checked_sub(32).map_or(0, |n| mix(bytes[n]).rotate_left(32));
            hash = hash.rotate_left(1) ^ mix(*b) ^ out;
            if (*b as i8) >= -0x40 && hash % ODDS == 0 && i >= 32 {
                // Bytes before `from` are not read, so a cut near it is only certain at the line's start.
                if (from == start || i >= GAP + 32) && hit.is_none_or(|h| i - h >= GAP) {
                    cuts.push(from + i);
                }
                hit = Some(i);
            }
        }
        let (placed, grid) = (cuts.len(), start + (here - start) / GRID * GRID);
        for g in [grid, grid + GRID, grid + 2 * GRID] {
            let preceding = |c: &usize| (g.saturating_sub(GRID)..g).contains(c);
            if reach > GRID
                && (start + 1..end).contains(&g)
                && !cuts[..placed].iter().any(preceding)
            {
                cuts.push(text.char_to_byte(text.byte_to_char(g)));
            }
        }
        cuts.sort_unstable();
        let byte = cuts.iter().rev().find(|c| **c <= here).map_or(start, |c| *c);
        let to = cuts.iter().find(|c| **c > here).map_or(end, |c| *c);
        let seen = (byte > start || from == start) && (to < end || from + bytes.len() == end);
        if reach > GRID || seen && to - byte <= GRID {
            return byte..to;
        }
    }
    start..end
}

/// The part of a line between two of its cuts and one of its rows.
#[derive(Clone)]
struct Paragraph {
    line: usize,
    chars: usize,
    /// The count of its chars, without the newline.
    len: usize,
    /// Whether the paragraph is the first of its line, and whether the paragraph is the last.
    first: bool,
    last: bool,
    galley: Arc<Galley>,
    marks: Vec<Option<Mark>>,
    /// Whether each of its chars is dotted under, because the caller points at it.
    pointing: Vec<bool>,
    /// The color of the line's number when a finding other than a hint starts on the line.
    wrong: Option<Color32>,
    side: Option<Side>,
    /// Each color literal that gets a swatch before it.
    swatches: Vec<(Range<usize>, Literal)>,
    /// The room under its last row for the block of the band that the paragraph ends.
    below: f32,
    /// The text drawn between its chars without being part of the text, such as a server's hints.
    phantoms: Vec<inlay::Phantom>,
    /// The room under the last row for the hints too long for their line.
    dropped_room: f32,
    /// The room over the first row for the old lines of a change.
    above: f32,
    row: usize,
}

impl Paragraph {
    fn height(&self) -> f32 {
        let last = self.row + 1 == self.galley.rows.len();
        self.galley.rows[self.row].rect().height()
            + if last { self.dropped_room + self.below } else { 0.0 }
            + self.lead()
    }

    /// The room over the row for old lines.
    fn lead(&self) -> f32 {
        if self.row == 0 { self.above } else { 0.0 }
    }

    fn bottom(&self) -> f32 {
        self.galley.rect.bottom() + self.dropped_room + self.below
    }

    /// The room that phantoms take before the char `at`.
    fn gap(&self, at: usize) -> f32 {
        inlay::gap(&self.phantoms, at, self.len)
    }

    /// How far the pills before the char `at` reach left over the char before it, and right over char `at`.
    fn overhang(&self, at: usize) -> (f32, f32) {
        inlay::overhang(&self.phantoms, at, self.len)
    }

    /// Steps past the paragraph to the char that starts the next one.
    fn next(&self) -> usize {
        self.chars + self.len + usize::from(self.last)
    }
}

/// Groups the findings that each line's chip says.
pub(super) fn chips<'r>(
    t: &Theme,
    regions: &'r [(Range<usize>, Meaning)],
    line: impl Fn(usize) -> usize,
) -> std::collections::BTreeMap<usize, Vec<(Color32, &'r Explanation)>> {
    let mut found: Vec<_> = (regions.iter())
        .filter_map(|(range, meaning)| {
            let (severity, why) = meaning.finding()?;
            (why.chip && severity != Severity::Hint).then_some((range.start, severity, why))
        })
        .map(|(start, severity, why)| (line(start), severity, start, why))
        .collect();
    found.sort_by_key(|&(line, severity, start, _)| (line, severity, start));
    let mut lines = std::collections::BTreeMap::<usize, Vec<_>>::new();
    for (line, severity, _, why) in found {
        lines.entry(line).or_default().push((severity_color(t, severity), why));
    }
    lines
}

/// Formats the first line of the first headline, then ` ×N` where all N first lines match, or ` +N` for the others.
pub(super) fn chip_words(whys: &[(Color32, &Explanation)]) -> String {
    let first = |why: &Explanation| why.headline.lines().next().unwrap_or_default().to_string();
    let headline = first(whys[0].1);
    match whys.len() {
        1 => headline,
        n if whys.iter().all(|(_, why)| first(why) == headline) => format!("{headline} ×{n}"),
        n => format!("{headline} +{}", n - 1),
    }
}

/// Returns the byte at `line`'s newline in `text`, or at the text's end.
fn end(text: &Rope, line: usize) -> usize {
    text.line_to_byte(line + 1) - usize::from(line + 1 < text.len_lines())
}

/// Slices the text within [`GRID`] chars of `at` on its line.
fn window(text: &Rope, at: usize) -> (Range<usize>, usize, String) {
    let line = text.char_to_line(at);
    let ends = text.line_to_char(line)..text.byte_to_char(end(text, line));
    let from = at.saturating_sub(GRID).max(ends.start);
    (ends.clone(), from, String::from(text.slice(from..(at + GRID).min(ends.end))))
}

/// Bounds the word at char `at` of `text` in chars, or its whole line if `whole` is set.
fn bounds(text: &Rope, at: usize, whole: bool) -> Range<usize> {
    let (ends, start, slice) = window(text, at);
    let chars: Vec<char> = slice.chars().collect();
    if whole {
        return ends.start..(ends.end + 1).min(text.len_chars());
    }
    let (mut from, mut to) = (at - start, at - start);
    while from > 0 && is_word_char(chars[from - 1]) {
        from -= 1;
    }
    while to < chars.len() && is_word_char(chars[to]) {
        to += 1;
    }
    start + from..start + to
}

/// A layout of the colored lines of a text.
#[derive(Clone, Copy)]
struct Lines<'a> {
    ui: &'a Ui,
    id: Id,
    text: &'a Rope,
    editor: &'a CodeEditor,
    runs: &'a dyn Runs,
    found: &'a [Range<usize>],
    current: Option<usize>,
    /// The preview of the replacement while the replace row of the bar is open.
    preview: Option<&'a super::find::Preview>,
    linked: Option<&'a Range<usize>>,
    /// The side in a conflict of each line from line `from`.
    sides: &'a [Option<Side>],
    from: usize,
    wrap: f32,
    /// The width that the first row of the text wraps short of.
    first_room: f32,
    /// The custom properties of a sheet.
    vars: &'a Vars,
    /// The line whose first row has the old lines of a change over it, and the room that they take.
    old: Option<(usize, f32)>,
    /// The paragraphs that were laid out with the other fields as they are.
    cache: &'a RefCell<Vec<Paragraph>>,
}

impl Lines<'_> {
    /// The paragraph that char `at` is in.
    fn paragraph(&self, at: usize) -> Paragraph {
        let covers =
            |p: &&Paragraph| (p.chars..p.next()).contains(&at) || p.last && at == p.chars + p.len;
        if let Some(found) = self.cache.borrow().iter().rev().find(covers) {
            return found.clone();
        }
        let paragraph = self.new_paragraph(at);
        self.cache.borrow_mut().push(paragraph.clone());
        paragraph
    }

    /// Lays out the paragraph that char `at` is in.
    ///
    /// The first row of the text is a paragraph of its own where that row wraps short of [`Lines::first_room`].
    fn new_paragraph(&self, at: usize) -> Paragraph {
        let (text, line) = (self.text, self.text.char_to_line(at));
        let (start, end, here) = (text.line_to_byte(line), end(text, line), text.char_to_byte(at));
        let Range { start: byte, end: to } = paragraph_bytes(text, start, end, here);
        if line == 0 && byte == start && self.first_room > 0.0 {
            let narrow = self.paragraph_of(line, byte..to, self.wrap - self.first_room);
            let rows = &narrow.galley.rows;
            if let Some(row) = rows.first().filter(|_| rows.len() > 1) {
                let cut = text.char_to_byte(narrow.chars + row.char_count_including_newline().0);
                if cut < to {
                    let part = if here < cut { byte..cut } else { cut..to };
                    return self.paragraph_of(line, part, self.wrap);
                }
            }
        }
        self.paragraph_of(line, byte..to, self.wrap)
    }

    /// Lays out the paragraph of the bytes `byte..to` of `line`, `wrap` wide.
    fn paragraph_of(
        &self,
        line: usize,
        Range { start: byte, end: to }: Range<usize>,
        wrap: f32,
    ) -> Paragraph {
        let (text, t) = (self.text, theme(self.ui));
        let (start, end) = (text.line_to_byte(line), end(text, line));
        let last = to == end;
        let (slice, chars) = (String::from(text.byte_slice(byte..to)), text.byte_to_char(byte));
        let within = |r: &Range<usize>, from: usize, len: usize| {
            r.start.saturating_sub(from).min(len)..r.end.saturating_sub(from).min(len)
        };
        let runs = self.runs.runs(text, byte..to);
        if !self.runs.settled() {
            self.ui.ctx().request_repaint();
        }
        let tokens = runs.iter().map(|(range, token)| (within(range, byte, to - byte), *token));
        let len = slice.chars().count();
        let side = line.checked_sub(self.from).and_then(|n| self.sides.get(n).copied()).flatten();
        let touching: Vec<_> = overlapping(&self.editor.regions, chars..chars + len).collect();
        // The number, on the first paragraph, is colored by what starts anywhere on the line.
        let (first, ends) = (byte == start, text.line_to_char(line)..=text.byte_to_char(end));
        let whole = overlapping(&self.editor.regions, *ends.start()..*ends.end());
        let starting = whole.take_while(|_| first).filter(|(r, _)| ends.contains(&r.start));
        // A hint leaves the number as it is, and a stale finding colors it faded.
        let severities = starting.filter_map(|(_, meaning)| meaning.finding());
        let severities = severities.filter(|(severity, _)| *severity != Severity::Hint);
        let worst = severities.min_by_key(|(severity, why)| (*severity, why.stale));
        let wrong = worst.filter(|_| side.is_none()).map(|(severity, why)| {
            let color = severity_color(&t, severity);
            if why.stale { t.stale(color) } else { color }
        });
        let regions =
            touching.iter().map(|(r, meaning)| (within(r, chars, len + 1), meaning.clone()));
        // Matches never overlap, so those on the line are a run of the sorted list.
        let lowest = self.found.partition_point(|m| m.end <= chars);
        let highest = self.found.partition_point(|m| m.start < chars + len);
        // An empty match on an empty line ends before the run and does not start in it.
        let run = lowest..highest.max(lowest);
        let found: Vec<_> = self.found[run].iter().map(|m| within(m, chars, len)).collect();
        let current =
            self.current.and_then(|at| at.checked_sub(lowest)).filter(|at| *at < found.len());
        let linked = self.linked.map(|r| within(r, chars, len));
        let tokens: Vec<_> = tokens.collect();
        let editor = CodeEditor { regions: Arc::new(regions.collect()), ..CodeEditor::default() };
        let marked = (&found[..], current, linked.as_ref());
        let mut job = colored(self.ui, self.id, &slice, (&editor, &tokens), marked, &[side]);
        if self.preview.is_some() {
            let byte = |at: usize| byte_at(&slice, at);
            for m in &found {
                super::restyle(&mut job, byte(m.start)..byte(m.end), |format| {
                    super::removal(&t, format)
                });
            }
        }
        job.wrap.max_width = wrap;
        let styles = self.editor.styles;
        let literals =
            self.editor.lang.map(|_| color::literals(&slice, styles, &tokens, self.vars));
        let char_at = |b: usize| slice[..b].chars().count();
        let swatches = (literals.into_iter().flatten())
            .map(|literal| {
                color::lead(&mut job, literal.bytes.start, color::ROOM);
                (char_at(literal.bytes.start)..char_at(literal.bytes.end), literal)
            })
            .collect();
        let marks = diagnostic_marks(&t, &slice, &editor.regions, &[side]);
        let mut pointing = vec![false; len];
        for range in &self.editor.pointing {
            let range = within(range, chars, len);
            pointing[range].fill(true);
        }
        // A hint at the end of the line belongs to its last paragraph, since no other paragraph starts at the newline.
        let places = chars..chars + len + usize::from(last);
        let mut phantoms = self.replacements(places.clone(), &job, &slice);
        inlay::settle(self.ui, &mut phantoms, &mut job, &slice);
        phantoms.extend(inlay::phantoms(self.ui, self.editor, places));
        // A replacement stays before a hint at the same char, next to the match that it replaces.
        phantoms.sort_by_key(|p| p.at);
        inlay::rooms(self.ui, &mut phantoms, &job, &slice);
        if !phantoms.is_empty() && wrap.is_finite() {
            let base = self.ui.fonts_mut(|f| f.layout_job(job.clone()));
            inlay::fit(&mut phantoms, &base, wrap, len);
        }
        let others: Vec<_> = phantoms.iter().filter(|p| !p.replacement).cloned().collect();
        inlay::lead(&mut job, &slice, &others);
        let galley = self.ui.fonts_mut(|f| f.layout_job(job));
        let dropped = match phantoms.iter().any(|p| p.dropped) {
            true => galley.rows.last().map_or(0.0, |row| row.rect().height()),
            false => 0.0,
        };
        // The line that ends a band leaves room for the band's block, at the block's height as last drawn.
        let band = self.editor.bands.iter().position(|band| band.lines.end == line + 1 && last);
        let block =
            band.and_then(|k| self.ui.data(|d| d.get_temp::<u32>(self.id.with(("block", k)))));
        let below = block.unwrap_or(0) as f32;
        // The old lines of a change past the text's end show over its last line.
        let last_line = text.len_lines() - 1;
        let above = match self.old {
            Some((at, room)) if first && at.min(last_line) == line => room,
            _ => 0.0,
        };
        Paragraph {
            line,
            chars,
            len,
            first,
            last,
            galley,
            marks,
            pointing,
            wrong,
            side,
            swatches,
            below,
            phantoms,
            dropped_room: dropped,
            above,
            row: 0,
        }
    }

    /// Previews the replacement of each match that ends in the chars `places` of the text.
    ///
    /// The chars are `slice` in the format of `job`.
    fn replacements(
        &self,
        places: Range<usize>,
        job: &LayoutJob,
        slice: &str,
    ) -> Vec<inlay::Phantom> {
        let Some(preview) = self.preview else { return Vec::new() };
        let t = theme(self.ui);
        let first = self.found.partition_point(|m| m.end < places.start);
        let candidates = self.found[first..].iter().take_while(|m| m.start < places.end);
        candidates
            .filter_map(|m| {
                // A match that takes in the line break shows its replacement before the break.
                let broken = self.text.get_char(m.end.checked_sub(1)?) == Some('\n');
                let at = m.end - usize::from(broken);
                let with = places.contains(&at).then(|| preview.of(self.text, m))?;
                let byte = byte_at(slice, (at - places.start).saturating_sub(1));
                let section = job.sections.iter().find(|s| s.byte_range.contains(&ByteIndex(byte)));
                let mut format = section.or(job.sections.last())?.format.clone();
                format.strikethrough = Stroke::NONE;
                super::addition(&t, &mut format);
                (!with.is_empty())
                    .then(|| inlay::replacement(self.ui, at - places.start, with, format))
            })
            .collect()
    }

    /// The row that char `at` is on.
    fn at(&self, at: usize) -> Paragraph {
        let mut paragraph = self.paragraph(at);
        paragraph.row = paragraph.galley.layout_from_cursor(CCursor::new(at - paragraph.chars)).row;
        paragraph
    }

    /// The row that char `at` starts or is inside of.
    fn starting(&self, at: usize) -> Paragraph {
        let mut paragraph = self.paragraph(at);
        let cursor = CCursor { prefer_next_row: true, ..CCursor::new(at - paragraph.chars) };
        paragraph.row = paragraph.galley.layout_from_cursor(cursor).row;
        paragraph
    }

    /// Moves `at` to the row below or above, or answers false at the end of the text.
    fn step(&self, at: &mut Paragraph, down: bool) -> bool {
        match down {
            true if at.row + 1 < at.galley.rows.len() => at.row += 1,
            false if at.row > 0 => at.row -= 1,
            true if at.next() <= self.text.len_chars() => *at = self.paragraph(at.next()),
            false if at.chars > 0 => {
                *at = self.paragraph(at.chars - 1);
                at.row = at.galley.rows.len() - 1;
            }
            _ => return false,
        }
        true
    }

    /// Moves the top row `at` through the rows above or below until `pixels` above the view fall within that row.
    fn settle(&self, at: &mut Paragraph, pixels: &mut f32) {
        while *pixels < 0.0 {
            if !self.step(at, false) {
                *pixels = 0.0;
                return;
            }
            *pixels += at.height();
        }
        while *pixels >= at.height() {
            *pixels -= at.height();
            if !self.step(at, true) {
                *pixels = 0.0;
            }
        }
    }

    /// Moves the top row `at` the least that shows the row of char `head` whole in a view `height` tall.
    fn show(&self, at: &mut Paragraph, pixels: &mut f32, head: usize, height: f32) {
        let target = self.at(head);
        let place = |at: &Paragraph| (at.chars, at.row);
        let above = place(&target) <= place(at);
        let (mut walk, mut y, mut rows) = (at.clone(), -*pixels, (height / at.height()) as usize);
        while place(&walk) < place(&target) && rows > 0 && self.step(&mut walk, true) {
            (y, rows) = (y + walk.height(), rows - 1);
        }
        // A row further down than the view has rows is below it.
        if above || place(&walk) < place(&target) {
            *pixels = if above { 0.0 } else { target.height() - height };
            *at = target;
            return;
        }
        *pixels += (y + target.height() - height).max(0.0);
    }

    /// Moves char `at` by `rows` rows up or down and keeps its column on screen.
    fn vertical(&self, at: usize, rows: usize, down: bool) -> usize {
        let mut place = self.at(at);
        let x = place.galley.pos_from_cursor(CCursor::new(at - place.chars)).center().x;
        if !(0..rows).all(|_| self.step(&mut place, down)) {
            return if down { self.text.len_chars() } else { 0 };
        }
        let y = place.galley.rows[place.row].rect().center().y;
        place.chars + usize::from(place.galley.cursor_from_pos(vec2(x, y)).index)
    }

    /// Moves by a word from `at` and crosses line ends.
    fn word(&self, at: usize, forth: bool) -> usize {
        let (ends, from, slice) = window(self.text, at);
        let column = CCursor::new(at - from);
        match forth {
            true if at >= ends.end => (at + 1).min(self.text.len_chars()),
            false if at == ends.start => at.saturating_sub(1),
            true => from + ccursor_next_word(&slice, column).index.0,
            false => from + ccursor_previous_word(&slice, column).index.0,
        }
    }

    /// Returns where `key` with `modifiers` moves the head `head`, in a view `page` rows tall.
    fn moved(&self, key: Key, modifiers: Modifiers, head: usize, page: usize) -> Option<usize> {
        let (text, line, end) = (self.text, self.text.char_to_line(head), self.text.len_chars());
        let rows = if matches!(key, Key::PageUp | Key::PageDown) { page } else { 1 };
        // The last line has no newline to stop before.
        let newline = usize::from(line + 1 < text.len_lines());
        Some(match (key, modifiers.command) {
            (Key::ArrowLeft, true) | (Key::Home, _) => text.line_to_char(line),
            (Key::ArrowRight, true) | (Key::End, _) => text.line_to_char(line + 1) - newline,
            (Key::ArrowUp, true) => 0,
            (Key::ArrowDown, true) => end,
            (Key::ArrowLeft | Key::ArrowRight, _) if modifiers.alt => {
                self.word(head, key == Key::ArrowRight)
            }
            (Key::ArrowLeft, false) => head.saturating_sub(1),
            (Key::ArrowRight, false) => (head + 1).min(end),
            (Key::ArrowUp | Key::PageUp, _) => self.vertical(head, rows, false),
            (Key::ArrowDown | Key::PageDown, _) => self.vertical(head, rows, true),
            _ => return None,
        })
    }

    /// The chars that Backspace or Delete removes from the caret `at`.
    fn deleted(&self, at: usize, forth: bool, modifiers: Modifiers) -> Range<usize> {
        let to = match modifiers {
            m if m.mac_cmd => self.moved([Key::Home, Key::End][usize::from(forth)], m, at, 1),
            m if m.alt || m.ctrl => Some(self.word(at, forth)),
            _ => None,
        };
        let step = if forth { (at + 1).min(self.text.len_chars()) } else { at.saturating_sub(1) };
        let to = to.filter(|to| *to != at).unwrap_or(step);
        at.min(to)..at.max(to)
    }
}

/// The bytes at a text's end that the top line at that end is cached by.
const TAIL: usize = 1 << 14;

/// The scroll of a text.
///
/// It also keeps the head of the selection as last drawn, so that the view follows the head only when the head moves.
#[derive(Clone, Copy, Default)]
struct Top {
    byte: usize,
    pixels: f32,
    head: Option<usize>,
    /// The points of the text left of the view when long lines do not wrap.
    left: f32,
}

/// The room in chars that the view keeps between a revealed caret and its left or right edge.
const SIDE_ROOM: f32 = 4.0;

/// Scrolls the text sideways from `left` and returns the new `left`.
///
/// - `wheel` is how far the wheel moved the text right, which scrolls at most to the end of the widest line on screen.
/// - `target` is the char that the view shows, such as a caret that moved, with [`SIDE_ROOM`] chars on either side.
/// - `(room, space)` is the width of the view's text and of a space.
///
/// The paragraphs are placed as if the text were not scrolled.
fn sideways_scroll(
    paragraphs: &[(Paragraph, Pos2)],
    left: f32,
    wheel: f32,
    target: Option<usize>,
    (room, space): (f32, f32),
) -> f32 {
    let widest =
        paragraphs.iter().map(|(p, _)| p.galley.rect.width() + inlay::trailing(&p.phantoms, p.len));
    let end = (widest.fold(0.0, f32::max) + space - room).max(0.0);
    let mut left = (left - wheel).min(end.max(left)).max(0.0);
    let found = target.and_then(|at| {
        let (paragraph, _) =
            paragraphs.iter().find(|(p, _)| (p.chars..=p.chars + p.len).contains(&at))?;
        let within = at - paragraph.chars;
        Some(paragraph.galley.pos_from_cursor(CCursor::new(within)).left() - paragraph.gap(within))
    });
    if let Some(x) = found {
        let side = space * SIDE_ROOM;
        if x < left + side {
            left = (x - side).max(0.0);
        } else if x > left + room - side {
            left = x - room + side;
        }
    }
    left
}

/// Draws the first line of a file over its text in the box `pin`, and returns whether a click asks for the file's top.
fn pin_header(
    ui: &Ui,
    painter: &Painter,
    id: Id,
    pin: Rect,
    at: Pos2,
    line: Arc<Galley>,
    row_height: f32,
) -> bool {
    let t = theme(ui);
    let response = ui.interact(pin, id, Sense::click_and_drag());
    painter.rect_filled(pin, 0.0, t.syntax.ground);
    painter.hline(pin.x_range(), pin.bottom(), Stroke::new(1.0, t.line));
    numbered(painter, &t, pos2(at.x, at.y + row_height * 0.5), 0, t.muted);
    painter.galley(at, line, t.text);
    response.on_hover_cursor(theme::key_cursor()).clicked()
}

/// Shows and types in `source` as [`CodeEditor::show_with_blocks`] says.
pub(super) fn view(
    ui: &mut Ui,
    source: &Rope,
    selection: &mut (usize, usize),
    editor: &CodeEditor,
    runs: &dyn Runs,
    block: &mut dyn FnMut(&mut Ui, usize),
) -> CodeResponse {
    let t = theme(ui);
    let id = ui.scope_id().with("code");
    let (fitted, typed) = (editor.within.is_some(), !editor.fixed);
    let rules = editor.rules;
    let (mut text, mut edits, mut replaced_text) = (source.clone(), Edits::new(), None);
    let font = FontId::monospace(CODE);
    let (row_height, space) = ui.fonts_mut(|f| (f.row_height(&font), f.glyph_width(&font, ' ')));
    let mut rect = ui.available_rect_before_wrap();
    let left = rect.left() + gutter(ui, editor, text.len_lines());
    let scroll = ui.spacing().scroll;
    let (edge, bar) =
        (if fitted { t.gap } else { inset(ui).y }, scroll.bar_width + scroll.bar_outer_margin);
    let height = rect.height() - edge * 2.0;
    // A block always wraps its long lines.
    let scrolls = editor.long_lines == LongLines::Scroll && !fitted;
    let wrap = if scrolls { f32::INFINITY } else { rect.right() - 4.0 - left };
    if typed {
        super::complete::escaped(ui, id, editor, source, *selection);
    }
    let focused = ui.memory(|m| m.has_focus(id));
    // An open menu takes the arrows and Enter, though the text keeps the focus that it goes back to.
    let keyed = focused && !crate::menu::takes_keys(ui.ctx());
    let (mut undo, mut redo, mut going, mut all) = (false, false, false, false);
    let (mut invoked, mut picked) = (None, None);
    let filter = egui::EventFilter {
        tab: true,
        horizontal_arrows: true,
        vertical_arrows: true,
        ..Default::default()
    };
    if keyed {
        ui.memory_mut(|m| m.set_focus_lock_filter(id, filter));
        let shortcut = egui::KeyboardShortcut::new;
        all = ui.input_mut(|i| {
            let mut pressed =
                |modifiers, key| crate::shortcut::consume(i, &shortcut(modifiers, key));
            redo = typed
                && (pressed(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)
                    || pressed(Modifiers::COMMAND, Key::Y));
            undo = typed && pressed(Modifiers::COMMAND, Key::Z);
            going = pressed(Modifiers::NONE, Key::F12);
            pressed(Modifiers::COMMAND, Key::A)
        });
        if all {
            *selection = (0, text.len_chars());
        }
        if typed {
            // A list open under the caret takes its keys first, Tab among them.
            (invoked, picked) =
                super::complete::keys(ui, id, editor, (&mut text, &mut edits), selection);
            super::lines::keys(ui, rules, (&mut text, &mut edits), selection);
        }
    }
    let mut find_requests = super::FindRequests::default();
    let (found, current, reveal) = match &editor.found {
        Some(found) => (Arc::new(found.clone()), super::find::current(found, *selection), None),
        None => {
            let results = &editor.find_results;
            let finding = find(ui, [id, id], &text, selection, rect, !typed, results);
            find_requests = finding.requests;
            if let Some(whole) = finding.replaced {
                (text, replaced_text) = (whole.clone(), Some(whole));
            }
            for (bytes, with) in finding.edits {
                let chars = text.byte_to_char(bytes.start)..text.byte_to_char(bytes.end);
                put((&mut text, &mut edits), chars, &with);
            }
            (finding.matches, finding.current, finding.reveal)
        }
    };
    // Only the editor's own bar previews its replacement, since a caller that gives the matches draws its own bar.
    // It is read after the find takes this frame's keys.
    let preview = match &editor.found {
        Some(_) => None,
        None => super::find::Find::load(ui, id).preview(&editor.find_results),
    };
    // The name Cmd is held over, as the last frame found it, since the text is laid out before the pointer is placed.
    let linked: Option<Range<usize>> = ui.data(|d| d.get_temp(id.with("linked"))).flatten();
    let line_sides = Vec::new();
    let vars = sheet_vars(ui, id, source, editor.styles);
    let changes: &[Change] = if fitted { &[] } else { &editor.changes };
    let peek_slot = id.with("peek");
    // The change whose old lines show, as the last frame left it, while that change still has the same lines.
    let peek = ui.data(|d| d.get_temp::<Peek>(peek_slot));
    let peek = peek.filter(|s| changes.get(s.change).is_some_and(|c| c.lines == s.lines));
    let old_rows =
        peek.as_ref().map_or_else(Vec::new, |s| old_rows(ui, id, editor, &changes[s.change], wrap));
    let room: f32 = old_rows.iter().map(|galley| galley.rect.height()).sum();
    let old_room =
        peek.as_ref().filter(|_| room > 0.0).map(|s| (changes[s.change].lines.start, room));
    let cache = RefCell::default();
    let lines = Lines {
        ui,
        id,
        text: source,
        editor,
        runs,
        found: &found,
        current,
        preview: preview.as_ref(),
        linked: linked.as_ref(),
        sides: &line_sides,
        from: 0,
        wrap,
        first_room: editor.first_room,
        vars: &vars,
        old: old_room,
        cache: &cache,
    };
    let composing = id.with("composing");
    // What each keystroke typed or deleted this frame and where, which may request completions.
    let mut typings = Vec::new();
    // Whether a key moved the caret, which may keep, refresh or drop the list of completions.
    let mut moved = false;
    for mut event in ui.input(|i| i.filtered_events(&filter)).into_iter().filter(|_| keyed) {
        // The space of Ctrl+Space, where a platform types it, belongs to the request and not to the text.
        if invoked.is_some() && matches!(&event, Event::Text(text) if text == " ") {
            continue;
        }
        let (low, high) = (selection.0.min(selection.1), selection.0.max(selection.1));
        if matches!(event, Event::Copy | Event::Cut) && low < high {
            ui.ctx().copy_text(String::from(text.slice(low..high)));
        }
        let ime = ui.data(|d| d.get_temp::<bool>(composing)).unwrap_or(false);
        let typing = match &mut event {
            Event::Text(text) if !["", "\n", "\r"].contains(&text.as_str()) => Some(text.clone()),
            // The pasted text is taken rather than copied.
            Event::Paste(pasted) if !pasted.is_empty() => Some(std::mem::take(pasted)),
            Event::Cut if low < high => Some(String::new()),
            Event::Ime(ImeEvent::Preedit { text, .. } | ImeEvent::Commit(text))
                if ime || !text.is_empty() =>
            {
                Some(text.clone())
            }
            Event::Key { key: Key::Backspace | Key::Delete, pressed: true, .. } => {
                Some(String::new())
            }
            _ => None,
        };
        let cache = RefCell::default();
        let working = Lines { text: &text, cache: &cache, ..lines };
        match (typing.filter(|_| typed), &event) {
            (Some(typing), _) => {
                let range = match event {
                    Event::Key { key, modifiers, .. } if low == high => {
                        working.deleted(low, key == Key::Delete, modifiers)
                    }
                    _ => low..high,
                };
                typings.push(match &event {
                    Event::Text(typed) if typed.chars().count() == 1 => {
                        typed.chars().next().map(|c| (range.start, CompletionCause::Typed(c)))
                    }
                    Event::Key { .. } if range.len() == 1 => {
                        Some((range.start, CompletionCause::Deleted))
                    }
                    _ => None,
                });
                let end = put((&mut text, &mut edits), range.clone(), typing);
                // A composition stays selected until it is committed, so the next replaces it.
                let preedit = matches!(event, Event::Ime(ImeEvent::Preedit { .. }));
                let preedit = preedit && end > range.start;
                *selection = if preedit { (range.start, end) } else { (end, end) };
                ui.data_mut(|d| d.insert_temp(composing, preedit));
            }
            (None, Event::Key { key, pressed: true, modifiers, .. }) => {
                let page = ((height / row_height) as usize).max(1);
                let head = match key {
                    Key::ArrowLeft if modifiers.is_none() && low < high => Some(low),
                    Key::ArrowRight if modifiers.is_none() && low < high => Some(high),
                    _ => working.moved(*key, *modifiers, selection.1.min(text.len_chars()), page),
                };
                if let Some(head) = head {
                    *selection = if modifiers.shift { (selection.0, head) } else { (head, head) };
                    moved |= selection.0 == selection.1;
                }
            }
            _ => {}
        }
    }
    let chars = text.len_chars();
    *selection = (selection.0.min(chars), selection.1.min(chars));
    // Only a lone keystroke requests completions, and a typed word char does so only outside a comment or a string.
    let cause = match typings[..] {
        [Some((at, CompletionCause::Typed(c)))] if super::complete::in_name(c) => {
            let quiet = !editor.completes_strings && super::complete::quiet(runs, source, at);
            (!quiet).then_some(CompletionCause::Typed(c))
        }
        [Some((_, cause))] => Some(cause),
        _ => None,
    };
    let cause = invoked.or(cause).or(moved.then_some(CompletionCause::Moved));
    let cause = cause.filter(|_| typed).map(|cause| (selection.1, cause));
    // The caller placed its hints, regions and ghost in the text before this frame's typing, so they move with the
    // typing until the caller moves them.
    let with_edits;
    let editor = match edits.is_empty() {
        true => editor,
        false => {
            with_edits = editor.follow_edits(source, &edits);
            &with_edits
        }
    };
    // The rest of the chosen completion follows the caret in place of the ghost that the caller gives.
    let ahead = (typed && focused)
        .then(|| super::complete::typeahead(ui, id, editor, &text, *selection))
        .flatten();
    let with_ahead;
    let editor = match ahead {
        Some(ghost) => {
            with_ahead = CodeEditor { ghost: Some(ghost), ..editor.clone() };
            &with_ahead
        }
        None => editor,
    };
    let cache = RefCell::default();
    let lines = Lines { text: &text, editor, cache: &cache, ..lines };
    let slot = id.with("top");
    let mut top: Top = ui.data(|d| d.get_temp(slot)).unwrap_or_default();
    if fitted {
        (top.byte, top.pixels) = (0, 0.0);
    }
    if !scrolls {
        top.left = 0.0;
    }
    let mut sideways = 0.0;
    // Selecting everything leaves the view where it stands.
    if all {
        top.head = Some(selection.1);
    }
    let mut at = lines.starting(text.byte_to_char(top.byte.min(text.len_bytes())));
    let track = rect.with_min_x(rect.right() - bar);
    let screen = (height / row_height) as usize + 1;
    let head = selection.1;
    let mut scrollbar = Scrollbar::new(id, track, bar);
    if !fitted {
        // The wheel over a block, as last drawn, is the block's first, such as an output that scrolls. What it leaves
        // scrolls the page in the next frame.
        let blocks: Vec<Rect> = ui.data(|d| d.get_temp(id.with("blocks"))).unwrap_or_default();
        let over = ui
            .input(|i| i.pointer.hover_pos())
            .is_some_and(|p| blocks.iter().any(|b| b.contains(p)));
        if ui.rect_contains_pointer(rect) && !over {
            top.pixels -= ui.input_mut(|i| std::mem::take(&mut i.smooth_scroll_delta.y));
            if scrolls {
                sideways = ui.input_mut(|i| std::mem::take(&mut i.smooth_scroll_delta.x));
            }
        }
        if let Some(fraction) = scrollbar.drag(ui) {
            let byte = (fraction * text.len_bytes() as f32) as usize;
            (at, top.pixels) = (lines.at(text.byte_to_char(byte.min(text.len_bytes()))), 0.0);
        }
        // Another view of the text, such as its rendered preview, may request a line and a part of the way through it.
        if let Some(line) = editor.scroll_to {
            // The part of the way through the line is a part of the way down the rows of its paragraph, so an empty
            // line holds a part as well as a wrapped one.
            let first = (line.max(0.0) as usize).min(text.len_lines().saturating_sub(1));
            at = lines.at(text.line_to_char(first));
            let rows = (line - first as f32).clamp(0.0, 0.999) * at.galley.rows.len() as f32;
            at.row = (rows as usize).min(at.galley.rows.len() - 1);
            top.pixels = (rows - at.row as f32) * at.height();
        }
        if let Some(target) = reveal.or(editor.reveal) {
            (at, top.pixels) = (lines.at(target.min(chars)), (row_height - height) / 2.0);
        } else if top.head != Some(head) {
            lines.show(&mut at, &mut top.pixels, head, height);
        }
        lines.settle(&mut at, &mut top.pixels);
        // The view stops where the last line's bottom meets its own. The rows below the top are walked rather than a
        // screen of lines counted, because a row can be a fraction of a point shorter than the font's row height.
        let (mut walk, mut filled) = (at.clone(), at.height() - top.pixels);
        while filled < height && lines.step(&mut walk, true) {
            filled += walk.height();
        }
        if filled < height {
            top.pixels -= height - filled;
            lines.settle(&mut at, &mut top.pixels);
        }
    }
    let start: usize =
        at.galley.rows[..at.row].iter().map(|r| r.char_count_including_newline().0).sum();
    top.byte = text.char_to_byte(at.chars + start);
    // How far the top is from the text's start and the bottom from its end, in screens up to one, which a linked view
    // blends its own ends by.
    // A line takes a row at least, so a screen's rows of lines past either end of the view need no walk to measure. A
    // row is at most a paragraph, so a screen's paragraphs of bytes past either end need none either.
    let screen_bytes = screen * 2 * GRID;
    let from_ends = match fitted {
        true => (1.0, 1.0),
        false => {
            let from_start = match at.line > screen || top.byte > screen_bytes {
                true => 1.0,
                false => {
                    let (mut up, mut above) = (at.clone(), top.pixels);
                    while above < height && lines.step(&mut up, false) {
                        above += up.height();
                    }
                    (above / height).min(1.0)
                }
            };
            let past = top.byte + screen_bytes * 2;
            let from_end = match text.len_lines() > at.line + screen * 2 || text.len_bytes() > past
            {
                true => 1.0,
                false => {
                    let (mut down, mut below) = (at.clone(), at.height() - top.pixels);
                    while below < height * 2.0 && lines.step(&mut down, true) {
                        below += down.height();
                    }
                    ((below - height) / height).clamp(0.0, 1.0)
                }
            };
            (from_start, from_end)
        }
    };
    // The line at the top of a view whose top row is `p`, with `pixels` of that row above the view, a part of the way
    // through the line. A line long enough to be cut into paragraphs is measured by its chars, and any other by rows.
    let line_at_top = |p: &Paragraph, pixels: f32| {
        let rows = p.galley.rows[..p.row].iter().map(|r| r.char_count_including_newline().0);
        let first = p.chars + rows.sum::<usize>();
        let line = text.char_to_line(first);
        let hidden = (pixels / p.height().max(1.0)).clamp(0.0, 1.0);
        let into = match p.first && p.last {
            true => (p.row as f32 + hidden) / p.galley.rows.len() as f32,
            false => {
                let row = p.galley.rows[p.row].char_count_including_newline().0 as f32;
                let chars = (first - text.line_to_char(line)) as f32 + hidden * row;
                chars / text.line(line).len_chars().max(1) as f32
            }
        };
        line as f32 + into.min(0.999)
    };
    // The line at the top, which a linked view follows.
    let top_line = line_at_top(&at, top.pixels);
    // `end_line` is the line at the top once the view is at the text's end. It depends only on the text's last bytes,
    // its count of lines and the view's size, so it is cached until they change.
    let tail = text.slice(text.byte_to_char(text.len_bytes().saturating_sub(TAIL))..);
    let ending = {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::hash::DefaultHasher::new();
        (text.len_lines(), rect.size().x.to_bits(), height.to_bits()).hash(&mut hasher);
        tail.chunks().for_each(|chunk| chunk.hash(&mut hasher));
        hasher.finish()
    };
    let cached: Option<(u64, f32)> = ui.data(|d| d.get_temp(id.with("end line")));
    let end_line = match (fitted, cached) {
        (true, _) => top_line,
        (false, Some((key, line))) if key == ending => line,
        (false, _) => {
            let mut last = lines.paragraph(chars);
            last.row = last.galley.rows.len() - 1;
            let mut filled = last.height();
            while filled < height && lines.step(&mut last, false) {
                filled += last.height();
            }
            let line = line_at_top(&last, (filled - height).max(0.0));
            ui.data_mut(|d| d.insert_temp(id.with("end line"), (ending, line)));
            line
        }
    };
    // Guides and the sides of a conflict look at most a screen past the view, to the nearest line with text, and at
    // the first paragraph of each line.
    let above = if fitted { 0 } else { at.line.saturating_sub(screen) };
    let below = match fitted {
        true => text.len_lines(),
        false => (at.line + screen * 2).min(text.len_lines()),
    };
    let mut prefixes = String::new();
    for line in (above..below).map(|line| text.line(line)) {
        let cut = line.byte_to_char(line.len_bytes().min(GRID));
        prefixes.extend(line.slice(..cut).chunks().chain((cut < line.len_chars()).then_some("\n")));
    }
    let (levels, line_sides) = (indents(&prefixes, rules.width), sides(&prefixes));
    // The sides change only the paragraphs of a conflict, so the others are drawn as they were measured.
    let sided = RefCell::default();
    let cache = if line_sides.iter().any(Option::is_some) { &sided } else { &cache };
    let lines = Lines { sides: &line_sides, from: above, cache, ..lines };
    let (mut y, mut paragraph) = (rect.top() + edge - top.pixels, lines.paragraph(at.chars));
    paragraph.row = at.row;
    // The paragraphs on screen, each with where its galley is drawn.
    let mut paragraphs: Vec<(Paragraph, Pos2)> = Vec::new();
    loop {
        let pos = pos2(left, y + paragraph.lead() - paragraph.galley.rows[paragraph.row].pos.y);
        y = pos.y + paragraph.bottom();
        let next = paragraph.next();
        paragraphs.push((paragraph, pos));
        if !fitted && y >= rect.bottom() || next > text.len_chars() {
            break;
        }
        paragraph = lines.paragraph(next);
    }
    if scrolls {
        let moved = (top.head != Some(selection.1)).then_some(selection.1);
        let room = (rect.right() - bar - left, space);
        top.left = sideways_scroll(
            &paragraphs,
            top.left,
            sideways,
            reveal.or(editor.reveal).or(moved),
            room,
        );
        for (_, pos) in &mut paragraphs {
            pos.x -= top.left;
        }
    }
    let lines_on_screen = paragraphs[0].0.line..paragraphs[paragraphs.len() - 1].0.line + 1;
    // The old lines of a change, which show over its first line and do not take the pointer.
    let old_block = paragraphs.iter().find(|(p, _)| p.above > 0.0).map(|(paragraph, pos)| {
        let top = pos.y + paragraph.galley.rows[0].rect().top();
        Rect::from_x_y_ranges(rect.x_range(), top - paragraph.above..=top)
    });
    let in_old = |pointer: &Pos2| old_block.is_some_and(|block| block.contains(*pointer));
    if fitted {
        rect = rect.with_max_y(y + edge);
    }
    // The text leaves the scrollbar's track to the bar, which a later widget over it would take the drags of.
    let sensed = if fitted { rect } else { rect.with_max_x(track.left()) };
    let response = ui.interact(sensed, id, Sense::click_and_drag());
    let response = response.on_hover_cursor(CursorIcon::Text);
    let hit = |pointer: Pos2| {
        let below =
            paragraphs.iter().find(|(paragraph, pos)| pointer.y < pos.y + paragraph.bottom());
        let (paragraph, pos) = below.or(paragraphs.last())?;
        Some(paragraph.chars + usize::from(paragraph.galley.cursor_from_pos(pointer - *pos).index))
    };
    let place = |at: usize| {
        let (paragraph, pos) =
            paragraphs.iter().find(|(p, _)| (p.chars..=p.chars + p.len).contains(&at))?;
        let rect = cursor_rect(&paragraph.galley, &CCursor::new(at - paragraph.chars), row_height);
        // A caret at a char that phantoms come before is drawn before them, next to the char before.
        let within = at - paragraph.chars;
        let gap = vec2(paragraph.gap(within) + paragraph.overhang(within).0, 0.0);
        Some(rect.translate(pos.to_vec2() - gap))
    };
    // Whether `pointer` is over the room that phantoms take before a char, which does not hover any char.
    let on_phantom = |pointer: Pos2| {
        paragraphs.iter().any(|(paragraph, _)| {
            let before = paragraph.phantoms.iter().filter(|p| !p.dropped && p.at < paragraph.len);
            before.into_iter().any(|phantom| {
                let width = paragraph.gap(phantom.at) + paragraph.overhang(phantom.at).0;
                let room = place(paragraph.chars + phantom.at)
                    .map(|caret| Rect::from_min_size(caret.min, vec2(width, caret.height())));
                room.is_some_and(|room| room.contains(pointer))
            })
        })
    };
    let (low, high) = (selection.0.min(selection.1), selection.0.max(selection.1));
    let button = PointerButton::Primary;
    let (pressed, released, down, shift, right) = ui.input(|i| {
        let pointer = &i.pointer;
        let right = pointer.button_pressed(PointerButton::Secondary);
        let (pressed, released) = (pointer.button_pressed(button), pointer.button_released(button));
        (pressed, released, pointer.button_down(button), i.modifiers.shift, right)
    });
    if let Some(pressed_char) = response.interact_pointer_pos().filter(|p| !in_old(p)).and_then(hit)
    {
        // A right press within the selection keeps it, so its menu acts on it; elsewhere it places the caret.
        if right && !(low..=high).contains(&pressed_char) {
            *selection = (pressed_char, pressed_char);
        } else if response.triple_clicked() || response.double_clicked() {
            let word = bounds(&text, pressed_char, response.triple_clicked());
            *selection = (word.start, word.end);
        } else if down || released {
            *selection = if pressed && !shift {
                (pressed_char, pressed_char)
            } else {
                (selection.0, pressed_char)
            };
        }
        if pressed || right {
            ui.memory_mut(|m| m.request_focus(id));
        }
    }
    let head = selection.1;
    let moved = top.head != Some(head);
    top.head = Some(head);
    ui.data_mut(|d| d.insert_temp(slot, top));
    let (caret_line, low, high) =
        (text.char_to_line(head), selection.0.min(selection.1), selection.0.max(selection.1));
    let painter = ui.painter_at(rect);
    // What follows the text is clipped at the gutter once the text scrolls left under it.
    let text_painter = match top.left > 0.0 {
        true => painter.with_clip_rect(painter.clip_rect().intersect(rect.with_min_x(left))),
        false => painter.clone(),
    };
    // A block is outlined and rounded, and a whole file is the page.
    let (radius, stroke) = match fitted {
        true => (t.radius, Stroke::new(1.0, t.line)),
        false => (Default::default(), Stroke::NONE),
    };
    painter.add(RectShape::new(rect, radius, t.syntax.ground, stroke, StrokeKind::Inside));
    let selected = if current.is_some() { t.found_current } else { t.selected_code() };
    // A block bands its caret's line only while it is typed in.
    let banded = !fitted || focused;
    let mut findings = chips(&t, &editor.regions, |at| text.char_to_line(at.min(text.len_chars())));
    // A line with ghost text shows no chip, since the line is being typed and the chip would sit over the ghost.
    if let Some(ghost) = &editor.ghost {
        findings.remove(&text.char_to_line(ghost.at.min(text.len_chars())));
    }
    // The color that a picker has open.
    let (picking_id, picker) = (id.with("picking"), id.with("picker"));
    let picker_open = Popup::is_id_open(ui.ctx(), picker);
    let picking = ui.data(|d| d.get_temp::<Picking>(picking_id)).filter(|_| picker_open);
    // The bands and selections go under the numbers and keys that the rows paint over them.
    let under = painter.add(Shape::Noop);
    let under_text = text_painter.add(Shape::Noop);
    // The span that a hover card describes, tinted under the text once the card is known to be up.
    let tint = painter.add(Shape::Noop);
    let pinned_change = peek.as_ref().filter(|s| s.pinned).map(|s| &changes[s.change]);
    let added_line = pinned_change.filter(|c| c.old.is_empty()).map(|c| c.lines.start);
    let rows = Rows {
        id,
        t,
        painter: &painter,
        editor,
        text: &text,
        rect,
        left,
        space,
        bar,
        levels: &levels,
        above,
        changes,
        added_line,
        caret_line: banded.then_some(caret_line),
        selection: low..high,
        selected,
        findings: &findings,
    };
    let RowParts {
        mut behind,
        behind_text,
        waves,
        phantoms,
        swatches,
        chips,
        band_ends,
        keys,
        mut keyed,
        menu_key,
        changed_rows,
        wedges,
        added_row,
    } = rows.draw(ui, &paragraphs);
    // The revert key of a pinned change is on its first old line, or else on its first line.
    let first_old =
        old_block.zip(old_rows.first()).map(|(b, g)| b.with_max_y(b.top() + g.rect.height()));
    let revert_row = pinned_change.and_then(|_| first_old.or(added_row));
    let change_marks = Marks {
        changes,
        rows: &changed_rows,
        wedges: &wedges,
        old: old_block,
        peek: peek.as_ref(),
    };
    let (next_peek, reverted) =
        change_marks.sense(ui, id, (rect, left), (&mut behind, &response), revert_row);
    if next_peek != peek {
        crate::window_memory::put(ui.ctx(), peek_slot, next_peek);
        ui.ctx().request_repaint();
    }
    painter.set(under, Shape::Vec(behind));
    text_painter.set(under_text, Shape::Vec(behind_text));
    for (paragraph, pos) in &paragraphs {
        text_painter.galley(*pos, paragraph.galley.clone(), t.text);
    }
    if let Some(block) = old_block {
        let mut top = block.top();
        for galley in &old_rows {
            painter.galley(pos2(left, top), galley.clone(), t.text);
            top += galley.rect.height();
        }
    }
    inlay::draw(ui, &text_painter, phantoms);
    // The wave of a diagnostic at the end of a line is one character past the text, which its clip does not reach.
    text_painter.extend(waves);
    for (square, chars, literal) in &swatches {
        let open = picking.as_ref().filter(|p| p.chars.start == chars.start);
        // It senses a drag too, since egui gives a press to the topmost widget that senses a drag, which the text does.
        let pressed =
            ui.interact(*square, id.with(("swatch", chars.start)), Sense::click_and_drag());
        let pressed = pressed.on_hover_cursor(theme::key_cursor());
        let color = open.map_or(literal.color, Picking::preview);
        color::swatch(&painter, &t, *square, color.color32(), pressed.hovered() || open.is_some());
        // The pointer resting on a swatch opens its picker as a note would, and a click opens it at once.
        let rested =
            pressed.hovered() && crate::popover::rested(ui.ctx(), id.with("swatch rest"), *square);
        if (pressed.clicked() || rested) && !picker_open {
            let written = String::from(text.slice(chars.clone()));
            if let Some(tool) = Tool::new(literal, &written, &vars) {
                let pinned = pressed.clicked();
                let under = *square;
                let opened =
                    Picking { chars: chars.clone(), written, under, pending: false, pinned, tool };
                ui.data_mut(|d| d.insert_temp(picking_id, opened));
                Popup::open_id(ui.ctx(), picker);
            }
        }
    }
    let mut open = None;
    // A card is set right of the chips on the rows that it covers, so that it hides none of them.
    let chip_rects: Vec<Rect> = chips.iter().map(|chip| chip.rect).collect();
    for Chip { line, rect: pill, galley, color, whys } in &chips {
        crate::pill::pill(ui, *pill, galley.clone(), *color);
        let over = ui.interact(*pill, id.with(("chip", *line)), Sense::hover());
        let card = Card { findings: whys.to_vec(), lang: editor.lang, ..Card::default() };
        let shown = crate::popover::card(
            ui.ctx(),
            over.id.with("pop"),
            &over,
            (*pill, &chip_rects),
            &card,
            false,
        );
        open = open.take().or(shown.flatten());
    }
    let on_chip =
        ui.ctx().pointer_hover_pos().is_some_and(|p| chip_rects.iter().any(|c| c.contains(p)));
    // A header is drawn pinned over the text once it is scrolled past, never typed in, and a click on it scrolls back
    // to the top.
    let header = editor.header && !fitted && (top.byte > 0 || top.pixels > edge);
    let pinned = header.then(|| lines.paragraph(0).galley);
    let hovered_char =
        response.hover_pos().filter(|pointer| !on_phantom(*pointer) && !in_old(pointer));
    let hovered_char = hovered_char.and_then(hit);
    let (hovered_char, goes) = (hovered_char, going.then_some(head));
    let mut blocks = Vec::new();
    let mut menus = Vec::new();
    let mut status = None;
    for BandEnd { band: k, row, bottom, reach } in band_ends {
        let (mut badge, mut right) = (Vec::new(), pos2(rect.right() - t.gap, row.center().y));
        let mut covered = Rect::NOTHING;
        if let Some((state, words)) = &editor.bands[k].status {
            // A count in brackets that starts the words, such as `[7]` or `[*]`, is in the code's face, and so is a
            // time after it.
            let count_end = words.starts_with('[').then(|| words.find(']')).flatten();
            let (count, rest) = words.split_at(count_end.map_or(0, |end| end + 1));
            let timed =
                !count.is_empty() && rest.trim_start().starts_with(|c: char| c.is_ascii_digit());
            let face = if timed { FontId::monospace(HINT) } else { FontId::proportional(HINT) };
            // The words already start with a space where a count comes before them.
            let words = [(rest, face), (count, FontId::monospace(HINT))];
            let words = words.into_iter().filter(|(text, _)| !text.is_empty());
            let faded = editor.bands[k].faded;
            for (at, galley, color, text) in
                crate::run_state::status(ui, &mut right, (*state, faded), words)
            {
                covered = covered.union(at);
                badge.push(crate::glyph::glyph_shape(ui, text, at.min, galley, color));
            }
        }
        // The block covers the rest of the row, where the caret and the selection would reach, and takes its clicks.
        let under = Rect::from_x_y_ranges(rect.x_range(), row.bottom()..=bottom);
        blocks.push(under);
        // The block is sunken only once the caller draws in it, so a row that holds only a status keeps the line's
        // color. It is clipped to the view as the lines are, so that it never draws over a panel below the view.
        let fill = painter.add(Shape::Noop);
        ui.interact(under.intersect(rect), id.with(("covered", k)), Sense::click());
        let column = under.with_min_x(left).with_max_y(f32::INFINITY);
        let inner =
            &mut ui.new_child(egui::UiBuilder::new().max_rect(column).id_salt(("block", k)));
        inner.shrink_clip_rect(rect);
        // A status that the line's text reaches, or comes within half a gap of, goes in the first row of the block.
        if !badge.is_empty() && right.x - t.gap * 0.5 < reach {
            inner.add_space(t.row);
            let lower = vec2(0.0, (row.height() + t.row) * 0.5);
            badge.iter_mut().for_each(|shape| shape.translate(lower));
            covered = covered.translate(lower);
        }
        if response.hover_pos().is_some_and(|p| covered.expand(t.gap * 0.5).contains(p)) {
            status = Some(k);
        }
        painter.extend(badge);
        let above = inner.min_rect().height();
        block(inner, k);
        if inner.min_rect().height() > above {
            painter.set(fill, Shape::rect_filled(under, 0.0, t.sunken));
        }
        menus.push((k, under.with_max_y(under.bottom().max(inner.min_rect().bottom()))));
        // What the caller drew ends a gap above the next line.
        let height = inner.min_rect().height();
        let height = if height > above { height + t.gap } else { height }.ceil() as u32;
        let slot = id.with(("block", k));
        if ui.data(|d| d.get_temp::<u32>(slot)) != Some(height) {
            ui.data_mut(|d| d.insert_temp(slot, height));
            ui.ctx().request_repaint();
        }
    }
    // What a block's output did not scroll, at either of its ends, scrolls the file in the next frame. A block of a
    // file, such as a notebook's cell, leaves it to the page that scrolls the blocks.
    if !fitted && ui.rect_contains_pointer(rect) {
        let left = ui.input_mut(|i| std::mem::take(&mut i.smooth_scroll_delta.y));
        if left != 0.0 {
            ui.data_mut(|d| d.get_temp_mut_or_default::<Top>(slot).pixels -= left);
            ui.ctx().request_repaint();
        }
    }
    ui.data_mut(|d| d.insert_temp(id.with("blocks"), blocks));
    let caret_at = place(head);
    let viewed = ui.memory(|m| m.has_focus(id)) && ui.input(|i| i.focused);
    if let Some(at) = caret_at.filter(|at| viewed && at.right() >= left) {
        caret(ui, &painter, id, head, at);
        if typed {
            let global = ui.ctx().layer_transform_to_global(ui.layer_id()).unwrap_or_default();
            let ime = egui::output::IMEOutput {
                purpose: egui::IMEPurpose::Normal,
                rect: global * rect,
                cursor_rect: global * at,
                should_interrupt_composition: false,
            };
            ui.output_mut(|o| o.ime = Some(ime));
        }
    }
    // A block scrolls the page to the char revealed, or to its caret as it moves.
    let revealed = editor.reveal.or(reveal).and_then(place);
    if fitted && let Some(at) = revealed.or(caret_at.filter(|_| moved && focused)) {
        ui.scroll_to_rect(at, revealed.map(|_| Align::Center));
    }
    let ends = text.char_to_byte(paragraphs[paragraphs.len() - 1].0.next().min(chars));
    let longer = top.byte > 0 || ends < text.len_bytes() || y > rect.bottom();
    if !fitted && longer {
        scrollbar.show(ui, rect, &text, top.byte..ends, (&found, current));
    }
    if let Some(galley) = pinned {
        let pin = rect.with_max_y(rect.top() + galley.size().y + edge * 2.0);
        let at = pos2(left, pin.top() + edge);
        if pin_header(ui, &painter, id.with("head"), pin, at, galley, row_height) {
            ui.data_mut(|d| d.insert_temp(slot, Top::default()));
        }
    }
    // A span starts at its first char itself, after the phantoms before that char, which a caret would come before.
    let span_start = |at: usize| {
        let (paragraph, _) =
            paragraphs.iter().find(|(p, _)| (p.chars..=p.chars + p.len).contains(&at))?;
        let within = at - paragraph.chars;
        let gap = vec2(paragraph.gap(within) + paragraph.overhang(within).0, 0.0);
        Some(place(at)?.translate(gap))
    };
    let under = |range: &Range<usize>| match (span_start(range.start), place(range.end)) {
        (Some(start), Some(end)) => Some(start.union(end)),
        (start, end) => start.or(end),
    };
    let (link, tinted) =
        super::hover::show(ui, &response, editor, hovered_char, (&chip_rects, on_chip), under);
    // The span that the hover describes is tinted while its card is up.
    if let Some(rect) = tinted {
        painter.set(tint, Shape::rect_filled(rect, 2.0, t.tint(t.accent)));
    }
    let open = open.or(link);
    let command = ui.input(|i| i.modifiers.command);
    // A link does not wait for the server.
    let ready = |(_, name): &(Range<usize>, Option<usize>)| {
        !editor.waiting || name.is_some_and(|k| editor.names[k].link)
    };
    let linking = hovered_char
        .filter(|_| command)
        .and_then(|at| editor.definition_at(&text, at, false))
        .filter(ready);
    let now = linking.as_ref().map(|(range, _)| range.clone());
    if now != linked {
        ui.data_mut(|d| d.insert_temp(id.with("linked"), now));
        ui.ctx().request_repaint();
    }
    if linking.is_some() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let mut defining = match response.clicked() {
        true => linking,
        false => goes.and_then(|head| editor.definition_at(&text, head, true)).filter(ready),
    };
    let (mut alternate, mut rename, mut acted, mut key_action) = (None, None, None, None);
    let mut picked_last = None;
    let menu_pick = super::context::show(
        ui,
        &response,
        &text,
        editor,
        hovered_char,
        (&keys, menu_key),
        low == high,
    );
    if let Some((pick, spot)) = menu_pick {
        match pick {
            Pick::Key => keyed = spot.line,
            Pick::Action(k) => acted = Some(k),
            Pick::Last(k) => picked_last = Some(k),
            Pick::KeyAction(k) => key_action = spot.line.map(|line| (line, k)),
            Pick::Alternate => alternate = spot.line,
            Pick::Define => defining = spot.name,
            Pick::Rename => rename = spot.at,
            Pick::Paste => {
                // The platform reads the clipboard and passes it to the text that has the focus.
                ui.memory_mut(|m| m.request_focus(id));
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            }
            Pick::Cut | Pick::Copy => {
                ui.ctx().copy_text(String::from(text.slice(low..high)));
                if matches!(pick, Pick::Cut) {
                    put((&mut text, &mut edits), low..high, "");
                    *selection = (low, low);
                }
            }
        }
    }
    if let Some(picking) = ui.data(|d| d.get_temp::<Picking>(picking_id)) {
        let drawn = swatches.iter().find(|(_, chars, _)| chars.start == picking.chars.start);
        let under = drawn.map(|(square, ..)| *square);
        let placed = Picking { under: under.unwrap_or(picking.under), ..picking };
        let picking = pick(ui, picker, placed, typed.then_some((&mut text, &mut edits)));
        crate::window_memory::put(ui.ctx(), picking_id, picking);
    }
    let (completing, clicked) = match caret_at.filter(|_| typed) {
        Some(at) => super::complete::show(ui, id, editor, (&mut text, &mut edits), selection, at),
        None => (None, None),
    };
    let picked = picked.or(clicked);
    ui.advance_cursor_after_rect(rect);
    let (go_to, definition) = match defining {
        Some((_, Some(k))) => (Some(k), None),
        defining => (None, defining.map(|(range, _)| range.start)),
    };
    let clicked = hovered_char.filter(|_| response.clicked());
    let clicked = clicked.and_then(|at| token_at(editor, &text, runs, at));
    // The menu, a picker or a completion may have made the text shorter since the hover.
    let hovered_word = hovered_char.map(|at| bounds(&text, at.min(text.len_chars()), false));
    CodeResponse {
        response,
        undo,
        redo,
        keyed,
        alternate,
        blocks: menus,
        go_to,
        definition,
        picked_action: acted,
        picked_last,
        rename,
        hovered_word,
        clicked,
        open,
        find_requests,
        edits,
        replaced: replaced_text,
        lines: lines_on_screen,
        top_line,
        end_line,
        ends: from_ends,
        status,
        key_action,
        completion_cause: cause,
        completing,
        picked_completion: picked,
        reverted,
    }
}

/// Finds the token that colors the char `at` of `text`.
fn token_at(editor: &CodeEditor, text: &Rope, runs: &dyn Runs, at: usize) -> Option<Token> {
    let regions = overlapping(&editor.regions, at..at + 1).filter(|(range, _)| range.contains(&at));
    let meant = regions.filter_map(|(_, meaning)| meaning.token());
    let bytes = text.try_char_to_byte(at).ok()?..text.try_char_to_byte(at + 1).ok()?;
    let lexed = || runs.runs(text, bytes).last().map(|(_, token)| *token);
    meant.last().or_else(lexed)
}

/// A color that a picker or a mixer has open.
#[derive(Clone)]
struct Picking {
    chars: Range<usize>,
    /// The text of its chars when last written.
    written: String,
    /// The swatch that the popover opens under.
    under: Rect,
    /// Whether the color was picked during a drag that has not ended, and is not yet written.
    pending: bool,
    /// Whether the popover stays open while the pointer is away.
    pinned: bool,
    tool: Tool,
}

/// The control that a popover moves to change a color.
#[derive(Clone)]
enum Tool {
    /// The hue, saturation, value and opacity of a color.
    Picker {
        form: Form,
        hsva: HsvaGamma,
    },
    Mixer(mix::Mixer),
}

impl Tool {
    /// The tool for `literal`, whose text is `written`, and none for a mix whose colors cannot be read.
    fn new(literal: &Literal, written: &str, vars: &Vars) -> Option<Tool> {
        match literal.form {
            Form::Mix => {
                let parts = mix::parts(written)?;
                let read = |color: &str| color::read_color(color, vars, 1);
                mix::Mixer::read(written, &parts, &read).map(Tool::Mixer)
            }
            form => Some(Tool::Picker { form, hsva: literal.color.hsva() }),
        }
    }
}

impl Picking {
    /// The color as the popover has it.
    fn preview(&self) -> Css {
        match &self.tool {
            Tool::Picker { hsva, .. } => Css::from_hsva(*hsva),
            Tool::Mixer(mixer) => mixer.result(),
        }
    }

    /// Writes the text of the popover's color over its chars.
    fn rewritten(&self) -> Option<String> {
        match &self.tool {
            Tool::Picker { form, hsva } => Some(color::written(*form, Css::from_hsva(*hsva))),
            Tool::Mixer(mixer) => mix::remixed(&self.written, mixer.share, mixer.space),
        }
    }
}

/// Reads the custom properties of the sheet `text`.
///
/// Only style sheets and the languages whose text is HTML have them. Only up to a megabyte of text is read.
fn sheet_vars(ui: &Ui, id: Id, text: &Rope, styles: Styles) -> Arc<Vars> {
    const LIMIT: usize = 1 << 20;
    if styles == Styles::None || text.len_bytes() > LIMIT {
        return Arc::default();
    }
    let slot = id.with("vars");
    if let Some((cached, vars)) = ui.data(|d| d.get_temp::<(Rope, Arc<Vars>)>(slot))
        && cached == *text
    {
        return vars;
    }
    let vars = Arc::new(color::definitions(&String::from(text)));
    ui.data_mut(|d| d.insert_temp(slot, (text.clone(), vars.clone())));
    vars
}

/// Shows the popover `id` of `picking`'s color and types its pick into `editing`.
///
/// It returns the color still open, or none where:
///
/// - the popover closed;
/// - the color's chars changed;
/// - the text cannot be edited.
fn pick(
    ui: &Ui,
    id: Id,
    mut picking: Picking,
    editing: Option<(&mut Rope, &mut Edits)>,
) -> Option<Picking> {
    let Some((text, edits)) = editing else {
        Popup::close_id(ui.ctx(), id);
        return None;
    };
    let chars = picking.chars.clone();
    let live = chars.end <= text.len_chars() && text.slice(chars) == picking.written.as_str();
    if !live {
        Popup::close_id(ui.ctx(), id);
        return None;
    }
    let (under, mut pinned) = (picking.under, picking.pinned);
    let outcome = crate::popover::picker(ui.ctx(), id, ui.layer_id(), under, &mut pinned, |ui| {
        match &mut picking.tool {
            Tool::Picker { hsva, .. } => color::picker(ui, hsva),
            Tool::Mixer(mixer) => mix::show(ui, mixer),
        }
    });
    picking.pinned = pinned || outcome == Some(true);
    if color::settles(ui, &mut picking.pending, outcome)
        && let Some(new) = picking.rewritten().filter(|new| *new != picking.written)
    {
        picking.chars.end = put((text, edits), picking.chars.clone(), &new);
        picking.written = new;
    }
    outcome.map(|_| picking)
}

impl CodeEditor {
    /// Finds the name at the char `at` that goes to a definition, or else the word there where `definitions`.
    ///
    /// It gives the chars and the index of the name. With `end`, a name counts at its end too.
    pub(super) fn definition_at(
        &self,
        text: &Rope,
        at: usize,
        end: bool,
    ) -> Option<(Range<usize>, Option<usize>)> {
        let name = self.name_before(at).filter(|&k| {
            let range = &self.names[k].range;
            range.contains(&at) || end && range.end == at
        });
        match name {
            Some(k) => self.names[k].goes.then(|| (self.names[k].range.clone(), Some(k))),
            None => Some((bounds(text, at, false), None))
                .filter(|(word, _)| self.definitions && !word.is_empty()),
        }
    }
}

/// A change whose old lines are open over its lines, and whether a click pinned them open.
#[derive(Clone, PartialEq)]
struct Peek {
    change: usize,
    /// The lines of the change.
    lines: Range<usize>,
    pinned: bool,
}

/// Finds the change among the sorted `changes` whose lines contain `line`.
fn containing(changes: &[Change], line: usize) -> Option<usize> {
    let k = changes.partition_point(|c| c.lines.start <= line).checked_sub(1)?;
    changes[k].lines.contains(&line).then_some(k)
}

/// Finds the change among `changes` that only deleted lines just before `line`.
fn deletion_at(changes: &[Change], line: usize) -> Option<usize> {
    let from = changes.partition_point(|c| c.lines.start < line);
    let mut at = changes[from..].iter().take_while(|c| c.lines.start == line);
    at.position(|c| c.lines.is_empty()).map(|k| from + k)
}

/// Lays out the old lines of `change` as code lines `wrap` wide.
///
/// The old text is colored whole, so that a string that one line opens colors the lines after it.
fn old_rows(ui: &Ui, id: Id, editor: &CodeEditor, change: &Change, wrap: f32) -> Vec<Arc<Galley>> {
    let text = change.old.join("\n");
    let lexed = CodeEditor { lang: editor.lang, ..CodeEditor::default() };
    let job = colored(ui, id.with("old"), &text, (&lexed, &[]), (&[], None, None), &[]);
    let mut jobs = vec![egui::text::LayoutJob::default()];
    let mut format = egui::TextFormat::default();
    for section in &job.sections {
        let bytes = section.byte_range.start.0..section.byte_range.end.0;
        for (n, line) in job.text[bytes].split('\n').enumerate() {
            if n > 0 {
                jobs.push(egui::text::LayoutJob::default());
            }
            if let Some(job) = jobs.last_mut().filter(|_| !line.is_empty()) {
                job.append(line, 0.0, section.format.clone());
            }
        }
        format = section.format.clone();
    }
    jobs.into_iter()
        .map(|mut job| {
            // A blank line lays out a run of no text, since a job of none gives its row no height.
            if job.sections.is_empty() {
                job.append("", 0.0, format.clone());
            }
            job.wrap.max_width = wrap;
            ui.fonts_mut(|f| f.layout_job(job))
        })
        .collect()
}

/// The marks right of the numbers of the changes on screen, and the old lines of the change that shows.
struct Marks<'a> {
    changes: &'a [Change],
    /// The rows on screen of the changes.
    rows: &'a [ChangedRow],
    /// Each deletion on screen and the boundary between two lines that it is on.
    wedges: &'a [(usize, f32)],
    /// Where the old lines of `peek` show, over its first line.
    old: Option<Rect>,
    /// The change whose old lines were open in the last frame.
    peek: Option<&'a Peek>,
}

/// The length of a deletion's wedge at rest and under the pointer.
const WEDGE: f32 = 5.0;
const WEDGE_OPEN: f32 = 6.0;

impl Marks<'_> {
    /// Draws and senses the marks in `rect` and adds their lines' bands to `behind`.
    ///
    /// It answers the change that shows from the next frame, and the change whose revert key at `revert_row` was
    /// clicked. A click on the `text` elsewhere than in the old lines hides a pinned change.
    fn sense(
        &self,
        ui: &Ui,
        id: Id,
        (rect, left): (Rect, f32),
        (behind, text): (&mut Vec<Shape>, &egui::Response),
        revert_row: Option<Rect>,
    ) -> (Option<Peek>, Option<usize>) {
        let t = theme(ui);
        let column = left - t.gap..=left;
        // Each change on screen, from its old lines through its last row.
        let mut spans: Vec<(usize, Rect)> = Vec::new();
        let old = self.peek.zip(self.old).map(|(peek, block)| (peek.change, block));
        let wedges = self.wedges.iter().map(|&(k, y)| {
            (k, Rect::from_x_y_ranges(column.clone(), y - t.gap * 0.75..=y + t.gap * 0.75))
        });
        for (k, area) in
            old.into_iter().chain(self.rows.iter().map(|row| (row.change, row.rect))).chain(wedges)
        {
            match spans.iter_mut().find(|(j, _)| *j == k) {
                Some((_, span)) => *span = span.union(area),
                None => spans.push((k, area)),
            }
        }
        let hit =
            |span: Rect| Rect::from_x_y_ranges(column.clone(), span.y_range()).intersect(rect);
        let (mut hovered, mut clicked) = (None, None);
        for &(k, span) in &spans {
            let sensed = ui.interact(hit(span), id.with(("change", k)), Sense::click());
            let sensed = sensed.on_hover_cursor(theme::key_cursor());
            if sensed.hovered() {
                hovered = Some((k, hit(span)));
            }
            clicked = clicked.or(sensed.clicked().then_some(k));
        }
        let open = |k: usize| self.peek.is_some_and(|peek| peek.change == k);
        let is_hovered = |k: usize| hovered.is_some_and(|(j, _)| j == k);
        let painter = ui.painter_at(rect);
        let bar = |y: egui::Rangef, wide: bool, color: Color32, look: change_mark::Look| {
            change_mark::bar(&painter, (left - t.gap * 0.5, y), wide, t.change_mark(color), look);
        };
        if let Some((_, block)) = old {
            behind.push(Shape::rect_filled(block, 0.0, t.old_line()));
            let staged = self.peek.is_some_and(|peek| self.changes[peek.change].staged);
            let look = change_mark::Look::new(staged, (true, true));
            bar(block.y_range(), true, t.danger, look);
        }
        for &ChangedRow { change: k, rect: row, ends } in self.rows {
            let band = Rect::from_x_y_ranges(rect.x_range(), row.y_range());
            let fill =
                if open(k) { Some(t.new_line()) } else { is_hovered(k).then(|| t.current_line()) };
            if let Some(fill) = fill {
                behind.push(Shape::rect_filled(band, 0.0, fill));
            }
            let added = self.changes[k].old.is_empty() || open(k);
            let color = if added { t.success } else { t.accent };
            let look = change_mark::Look::new(self.changes[k].staged, ends);
            bar(row.y_range(), open(k) || is_hovered(k), color, look);
        }
        // A deletion whose old lines show is marked at their left instead. Under the pointer its wedge grows and
        // deepens, and a hairline across the code shows where the old lines open.
        for &(k, y) in self.wedges.iter().filter(|(k, _)| !open(*k)) {
            let (x, wedge_hovered) = (left - t.gap + 0.5, is_hovered(k));
            let (long, half) =
                if wedge_hovered { (WEDGE_OPEN, WEDGE_OPEN * 0.75) } else { (WEDGE, WEDGE * 0.7) };
            let color = if wedge_hovered { t.danger } else { t.change_mark(t.danger) };
            painter.add(change_mark::wedge(
                pos2(x, y),
                (long, half),
                color,
                self.changes[k].staged,
            ));
            if wedge_hovered {
                let seam = Rect::from_x_y_ranges(left..=rect.right(), y - 0.5..=y + 0.5);
                behind.push(Shape::rect_filled(seam, 0.0, t.change_mark(t.danger)));
            }
        }
        let mut next = self.peek.cloned();
        let peek = |k: usize, pinned: bool| Peek {
            change: k,
            lines: self.changes[k].lines.clone(),
            pinned,
        };
        // Old lines that a rest opened hide once the pointer leaves both their mark and them.
        let pointer = ui.input(|i| i.pointer.hover_pos());
        let areas = spans.iter().filter(|(k, _)| open(*k)).map(|(_, span)| hit(*span));
        let areas: Vec<Rect> = areas.chain(self.old).collect();
        let within = pointer.is_some_and(|p| areas.iter().any(|area| area.contains(p)));
        if next.as_ref().is_some_and(|s| !s.pinned) && !within {
            next = None;
        }
        if let Some((k, area)) = hovered {
            let rested = crate::popover::rested_on_change(ui.ctx(), id.with("change rest"), area);
            if rested && next.is_none() {
                next = Some(peek(k, false));
            }
        }
        if let Some(k) = clicked {
            next = Some(peek(k, true));
            ui.memory_mut(|m| m.request_focus(id));
        }
        let mut reverted = None;
        if let Some(pinned) = self.peek.filter(|peek| peek.pinned) {
            let in_old = text
                .interact_pointer_pos()
                .is_some_and(|p| self.old.is_some_and(|b| b.contains(p)));
            let elsewhere = text.clicked() && !in_old;
            let escaped = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
            if (elsewhere || escaped) && clicked.is_none() {
                next = None;
            }
            if let Some(row) = revert_row {
                let square =
                    crate::layout::square(rect.left() + inset(ui).x, row.center().y, key(&t));
                let pressed =
                    ui.interact(square, id.with(("revert", pinned.change)), Sense::click());
                let found = LineKey {
                    glyph: crate::icon::ARROW_ARC_LEFT,
                    note: "Revert Change".into(),
                    ..LineKey::new(pinned.lines.start, "Revert Change")
                };
                if face(ui, square, pressed, &found).clicked() {
                    (reverted, next) = (Some(pinned.change), None);
                }
            }
        }
        (next, reverted)
    }
}
