//! A find in every file of the workspace.
//!
//! Matches look as they do in the editor's find. With the replace row open, each match shows as a removal and its
//! replacement as an addition.

use crate::tree;
use std::ops::Range;

use egui::text::TextFormat;
use egui::{Align2, Color32, FontId, Id, Label, Rect, RichText, Sense, Stroke, Ui, Vec2, pos2};
use lex::Lang;
use lex::lines::sides;

use super::query::Query;
use super::recall;
use super::{CodeEditor, addition, colored, removal, restyle};
use crate::button;
use crate::theme::{CODE, HINT, theme};
use crate::tree::Tag;
use crate::{find, heading, icon, multifile};

/// The most chars of a line that an excerpt shows.
const WIDEST: usize = 400;
/// The chars that a cut line keeps before its first match.
const LEAD: usize = 40;
/// The widest that a box of the bar grows, in rows.
const WIDEST_BOX: f32 = 32.0;

/// The search that the bar asks for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Form {
    pub query: Query,
    pub replacement: String,
    /// Whether the replace row is open and previews each replacement.
    pub replacing: bool,
}

/// The bar's report of the search.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tally {
    /// The query is empty.
    Idle,
    /// The search is running.
    Searching { matches: usize, on_page: usize },
    /// The query is not a valid regular expression.
    Wrong,
    /// The search is done.
    Found { matches: usize, files: usize, on_page: usize },
}

impl Tally {
    /// Returns whether the page has matches to step through.
    fn stepping(self) -> bool {
        matches!(self, Tally::Searching { on_page: 1.., .. } | Tally::Found { on_page: 1.., .. })
    }

    /// Returns whether the search is done and every match is on the page.
    fn replaceable(self) -> bool {
        matches!(self, Tally::Found { matches: all @ 1.., on_page, .. } if on_page == all)
    }
}

/// The requests that a frame of the bar makes of the search.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Asks {
    /// The query or a toggle changed.
    pub changed: bool,
    pub next: bool,
    pub previous: bool,
    pub replace_all: bool,
}

/// The box of the bar that takes the focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Query,
    Replacement,
}

/// The action that a press on a heading or an excerpt asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    /// A click on a heading folds or unfolds its file.
    Fold,
    /// A click on a line opens its file there.
    Open,
    /// A click on the key leaves a file's or a line's matches out of the replacement, or brings them back.
    Exclude,
}

/// One line of an excerpt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line<'a> {
    /// The line's index in its file, from 0.
    pub number: usize,
    pub text: &'a str,
    /// The bytes of each match, and its replacement while one is previewed.
    pub spans: Vec<(Range<usize>, Option<String>)>,
    /// Whether the replacement leaves this line's matches out.
    pub excluded: bool,
    /// The index in `spans` of the current match.
    pub current: Option<usize>,
}

/// Derives the ids of the bar's query and replacement under `id`.
fn boxes(id: Id) -> [Id; 2] {
    [id.with("query"), id.with("replacement")]
}

/// Draws the bar and selects the text of the box `focus`.
pub fn bar(
    ui: &mut Ui,
    id: Id,
    form: &mut Form,
    (tally, at): (Tally, Option<usize>),
    focus: Option<Field>,
) -> Asks {
    let t = theme(ui);
    let [query, replacement] = boxes(id);
    let mut asks = Asks::default();
    let aim = match focus {
        Some(Field::Query) => Some((query, &form.query.text)),
        Some(Field::Replacement) => Some((replacement, &form.replacement)),
        None => None,
    };
    if let Some((aim, text)) = aim {
        find::focus(ui, aim, text);
    }
    if crate::face::focused(ui, query) {
        let enter = ui.input_mut(find::entered);
        (asks.previous, asks.next) = (enter == Some(false), enter == Some(true));
    }
    let margin = egui::Margin::symmetric(t.gap as i8, (t.gap * 0.5) as i8);
    egui::Frame::new().inner_margin(margin).show(ui, |ui| {
        ui.spacing_mut().item_spacing = Vec2::splat((t.gap * 0.5).round());
        // The boxes stop at a reading width, before the toggles and steps.
        let width = (ui.available_width() - t.row * 12.0).clamp(t.row * 6.0, WIDEST_BOX * t.row);
        let mut left = 0.0;
        ui.horizontal(|ui| {
            form.replacing ^= button::glyph(ui, tree::caret(form.replacing), "Replace").clicked();
            let hint = "Find in Workspace";
            let boxed =
                recall::boxed(ui, (query, recall::Kind::Query), &mut form.query.text, hint, width);
            asks.changed |= boxed.changed();
            left = boxed.rect.left();
            asks.changed |= find::toggle_query(ui, &mut form.query);
            let [previous, next] = find::step_keys(ui, tally.stepping(), count_status(tally, at));
            asks.previous |= previous;
            asks.next |= next;
        });
        if form.replacing {
            ui.horizontal(|ui| {
                ui.add_space(left - ui.cursor().left());
                let boxed = (replacement, recall::Kind::Replacement);
                recall::boxed(ui, boxed, &mut form.replacement, "Replace", width);
                // A replace applies only previewed matches, so it waits until every match is on the page.
                asks.replace_all =
                    ui.add_enabled(tally.replaceable(), egui::Button::new("Replace all")).clicked();
            });
        }
    });
    // A step runs the query, and a replace runs the replacement too.
    if asks.next || asks.previous || asks.replace_all {
        let replacement = asks.replace_all.then_some(form.replacement.as_str());
        recall::remember_find(ui.ctx(), &form.query, replacement);
    }
    asks
}

/// Formats the count of matches on the page.
fn count_status(tally: Tally, at: Option<usize>) -> (String, bool) {
    match tally {
        Tally::Idle | Tally::Wrong => (String::new(), false),
        Tally::Searching { on_page: 0, .. } => (find::SEARCHING.to_owned(), false),
        Tally::Searching { on_page, .. } | Tally::Found { on_page, .. } => {
            (find::tally(at, on_page as u64), false)
        }
    }
}

/// Draws the report of the search under the bar.
///
/// - Without matches, the page says so in its middle, or says that the search runs or the query is invalid.
/// - With matches, a line over them says that only the first are shown.
/// - While the search runs, the top right says so.
pub fn status(ui: &mut Ui, tally: Tally, empty: bool) {
    let t = theme(ui);
    let text = |status: &str, color| RichText::new(status).size(HINT).color(color);
    if empty {
        let status = match tally {
            Tally::Idle | Tally::Found { matches: 1.., .. } => return,
            Tally::Searching { .. } => text(find::SEARCHING, t.muted),
            Tally::Wrong => text(find::WRONG, t.danger),
            Tally::Found { .. } => text("No matches", t.muted),
        };
        ui.centered_and_justified(|ui| ui.add(Label::new(status)));
        return;
    }
    let top = ui.max_rect().right_top() + Vec2::new(-t.gap * 2.0, t.gap * 0.5);
    if let Tally::Searching { .. } = tally {
        let font = FontId::proportional(HINT);
        // A layer above the page, since the matches are drawn after it.
        let layer = egui::LayerId::new(egui::Order::Middle, ui.scope_id().with("searching"));
        ui.ctx().layer_painter(layer).text(top, Align2::RIGHT_TOP, find::SEARCHING, font, t.muted);
    }
    if let Tally::Searching { matches, on_page } | Tally::Found { matches, on_page, .. } = tally
        && on_page < matches
    {
        let margin = egui::Margin::symmetric(t.gap as i8, (t.gap * 0.5) as i8);
        let note = format!("Showing the first {on_page} of {matches} matches");
        egui::Frame::new()
            .inner_margin(margin)
            .show(ui, |ui| ui.add(Label::new(text(&note, t.muted))));
    }
}

/// Draws a file's heading.
///
/// A folded file shows a caret and the count of its hidden matches. Under the pointer the heading shows the key that
/// leaves the file out of the replacement.
pub fn heading(
    ui: &mut Ui,
    path: &str,
    tag: Option<Tag>,
    excluded: bool,
    hidden: Option<usize>,
) -> Option<Press> {
    let t = theme(ui);
    let words = hidden.map(|count| {
        let matches = if count == 1 { "1 match".to_owned() } else { format!("{count} matches") };
        (matches, t.gap, TextFormat::simple(FontId::monospace(CODE), t.subtle))
    });
    let (glyph, note) = exclude(excluded);
    heading::draw(
        ui,
        &heading::Heading {
            path,
            tag,
            struck: excluded,
            folded: hidden.is_some(),
            words: words.into_iter().collect(),
            keys: &[(glyph, note, Press::Exclude)],
            folder: None,
            press: Press::Fold,
        },
    )
}

/// The glyph and the note of the key that leaves matches out of the replacement, or brings them back.
fn exclude(excluded: bool) -> (&'static str, &'static str) {
    match excluded {
        true => (icon::PLUS, "Replace these matches"),
        false => (icon::X, "Leave these matches out of the replacement"),
    }
}

/// Draws an excerpt and returns the line pressed.
pub fn excerpt(
    ui: &mut Ui,
    id: Id,
    lines: &[Line],
    lang: Option<Lang>,
    digits: usize,
) -> Option<(usize, Press)> {
    let t = theme(ui);
    let (text, marks) = excerpt_text(lines);
    // A match without a preview looks as it does in the editor's find, and a preview looks like a diff.
    let matches: Vec<&Mark> = marks.iter().filter(|m| m.kind == Kind::Match).collect();
    let found: Vec<Range<usize>> = matches.iter().map(|m| chars(&text, m.bytes.clone())).collect();
    let current = matches.iter().position(|m| m.current);
    let editor = CodeEditor { lang, ..CodeEditor::default() };
    let mut job = colored(ui, id, &text, (&editor, &[]), (&found, current, None), &sides(&text));
    for mark in &marks {
        restyle(&mut job, mark.bytes.clone(), |format| match mark.kind {
            // The current match keeps its colors under a preview, to show where a step went.
            Kind::Old if mark.current => {
                let ink = t.found_current_text;
                (format.background, format.color) = (t.found_current, ink);
                format.strikethrough = Stroke::new(1.0, ink);
            }
            Kind::Old => removal(&t, format),
            Kind::New => addition(&t, format),
            Kind::Match => {}
            Kind::Excluded => {
                format.color = t.muted;
                format.background = Color32::TRANSPARENT;
            }
        });
    }
    job.wrap.max_width = f32::INFINITY;
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let gutter = multifile::gutter(ui, digits);
    let height = galley.size().y;
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::click());
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let pointer = ui.input(|i| i.pointer.hover_pos()).filter(|p| rect.contains(*p));
    let mut pressed = None;
    for (k, (row, line)) in galley.rows.iter().zip(lines).enumerate() {
        let band = Rect::from_x_y_ranges(
            rect.x_range(),
            rect.top() + row.min_y()..=rect.top() + row.max_y(),
        );
        let over = pointer.is_some_and(|p| band.contains(p));
        if over {
            painter.rect_filled(band, 0.0, t.hover_wash());
        }
        let color = if line.spans.is_empty() { t.subtle } else { t.muted };
        multifile::number(ui, &painter, (band, gutter), line.number, color);
        if over && !line.spans.is_empty() {
            let key = crate::layout::square(rect.right() - t.gap - t.row, band.center().y, t.row);
            let (glyph, note) = exclude(line.excluded);
            if heading::key(ui, key, id.with(("exclude", k)), glyph, note) {
                pressed = Some((k, Press::Exclude));
            }
        }
        if over && response.clicked() && pressed.is_none() {
            pressed = Some((k, Press::Open));
        }
    }
    painter.galley(pos2(rect.left() + gutter, rect.top()), galley, t.text);
    pressed
}

/// Draws the mark between two excerpts of a file.
pub fn skip(ui: &mut Ui, digits: usize) {
    crate::skip::mark(ui, ui.max_rect(), multifile::gutter(ui, digits));
}

/// The kind of mark that a range of an excerpt's text draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Match,
    /// A match with a previewed replacement.
    Old,
    /// The previewed replacement of the match before it.
    New,
    /// A match that the replacement leaves out.
    Excluded,
}

/// A range of an excerpt's text and how to draw it.
struct Mark {
    bytes: Range<usize>,
    kind: Kind,
    current: bool,
}

/// Lays out the text of an excerpt and its marks.
fn excerpt_text(lines: &[Line]) -> (String, Vec<Mark>) {
    let (mut text, mut marks) = (String::new(), Vec::new());
    for (k, line) in lines.iter().enumerate() {
        if k > 0 {
            text.push('\n');
        }
        let first = line.spans.first().map_or(0, |(span, _)| span.start);
        let (from, to) = window(line.text, first);
        if from > 0 {
            text.push('…');
        }
        let mut at = from;
        for (k, (span, with)) in line.spans.iter().enumerate() {
            if span.start < at || span.end > to {
                continue;
            }
            let current = line.current == Some(k);
            text.push_str(&line.text[at..span.start]);
            let start = text.len();
            text.push_str(&line.text[span.clone()]);
            let kind = match (line.excluded, with) {
                (true, _) => Kind::Excluded,
                (false, Some(_)) => Kind::Old,
                (false, None) => Kind::Match,
            };
            marks.push(Mark { bytes: start..text.len(), kind, current });
            if let Some(with) = with.as_ref().filter(|_| !line.excluded) {
                let start = text.len();
                text.push_str(with);
                marks.push(Mark { bytes: start..text.len(), kind: Kind::New, current });
            }
            at = span.end;
        }
        text.push_str(&line.text[at..to]);
        if to < line.text.len() {
            text.push('…');
        }
    }
    (text, marks)
}

/// Picks the part of `line` that an excerpt shows.
fn window(line: &str, first: usize) -> (usize, usize) {
    if line.chars().count() <= WIDEST {
        return (0, line.len());
    }
    let before =
        line[..first].char_indices().rev().nth(LEAD.saturating_sub(1)).map_or(0, |(at, _)| at);
    let to = line[before..].char_indices().nth(WIDEST).map_or(line.len(), |(at, _)| before + at);
    (before, to)
}

/// Converts `bytes` of `text` to chars.
fn chars(text: &str, bytes: Range<usize>) -> Range<usize> {
    let start = text[..bytes.start].chars().count();
    start..start + text[bytes].chars().count()
}
