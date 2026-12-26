//! Text that is drawn between the chars of a line.
//!
//! A server's hint is a pill, and the ghost of a completion or of a call's parameters is plain text in `subtle`. The
//! preview of a replacement is text that a diff adds. Each takes room before the char that it is drawn before, so that the chars keep their places in the text.
//! The caret, a click and a selection therefore only ever reach real chars.

use std::ops::Range;
use std::sync::Arc;

use egui::text::{ByteIndex, CharIndex, LayoutJob, TextFormat};
use egui::{Color32, FontId, Galley, Pos2, Rect, Ui, pos2, vec2};

use super::color;
use super::{CodeEditor, Ghost, Inlay};
use crate::theme::{CODE, HINT, HintInk, theme};

/// The room between a pill and the text on either side of it.
const MARGIN: f32 = 2.0;

/// The room that a pill narrows to between its edge and the ink of the glyph next to the pill.
const INK: f32 = 3.0;

/// The room inside a pill on either side of its words.
const PAD: f32 = 4.0;

/// The height of a pill.
const PILL: f32 = 16.0;

/// The mark that starts the row of a hint too long for its line.
const DROPPED: &str = "└";

/// The mark that ends the row of a dropped hint that ends at its place, because the row would run past the right edge.
const FLIPPED: &str = "┘";

/// Text drawn before a char of a paragraph.
#[derive(Clone)]
pub(super) struct Phantom {
    /// The char of the paragraph that it is drawn before.
    pub(super) at: usize,
    pub(super) galley: Arc<Galley>,
    /// Whether it is a hint's pill rather than a ghost.
    pub(super) pill: bool,
    /// Whether the phantom previews a replacement.
    pub(super) replacement: bool,
    /// Whether the phantom goes on a row of its own under the line.
    pub(super) dropped: bool,
    /// Whether the phantom may drop below its line.
    pub(super) droppable: bool,
    /// Whether the phantom is a hint that shows only on request.
    pub(super) peek: bool,
    /// The room between a pill and the cells of the chars on its left and right.
    ///
    /// It is negative where the pill reaches over a blank part of a cell, which is at ceiling half a space.
    pub(super) room: (f32, f32),
}

impl Phantom {
    /// The room that it takes in its line.
    pub(super) fn width(&self) -> f32 {
        let room = if self.pill { self.room.0 + self.room.1 + 2.0 * PAD } else { 0.0 };
        self.galley.size().x + room
    }

    /// How far the pill reaches left over the cell of the char before it, and right over the cell of its char.
    fn overhang(&self) -> (f32, f32) {
        match self.pill && !self.dropped {
            true => ((-self.room.0).max(0.0), (-self.room.1).max(0.0)),
            false => (0.0, 0.0),
        }
    }
}

/// Collects the phantoms of `editor` before the chars `chars` of the text.
///
/// A ghost comes before a hint at the same char, since it follows the caret.
pub(super) fn phantoms(ui: &Ui, editor: &CodeEditor, chars: Range<usize>) -> Vec<Phantom> {
    let t = theme(ui);
    let ink = t.hint(crate::decorations(ui.ctx()).typehints);
    let ghost = editor.ghost.iter().filter(|g| chars.contains(&g.at) && !g.text.is_empty());
    let ghosts = ghost.map(|Ghost { at, text, .. }| {
        let galley = ui.painter().layout_no_wrap(text.clone(), FontId::monospace(CODE), t.subtle);
        Phantom {
            at: at - chars.start,
            galley,
            pill: false,
            replacement: false,
            dropped: false,
            droppable: false,
            peek: false,
            room: (0.0, 0.0),
        }
    });
    let first = editor.inlays.partition_point(|i| i.at < chars.start);
    let inlays = editor.inlays[first..].iter().take_while(|i| chars.contains(&i.at));
    let pills = inlays.filter(|i| !i.label.trim().is_empty()).map(
        |Inlay { at, label, droppable, peek, .. }| {
            let galley = ui.painter().layout_job(label_job(&ink, editor.lang, label));
            Phantom {
                at: at - chars.start,
                galley,
                pill: true,
                replacement: false,
                dropped: false,
                droppable: *droppable && !peek,
                peek: *peek,
                room: (MARGIN, MARGIN),
            }
        },
    );
    let mut phantoms: Vec<Phantom> = ghosts.chain(pills).collect();
    phantoms.sort_by_key(|p| p.at);
    phantoms
}

/// Lays out the replacement `with` in `format` before the char `at` of a paragraph.
pub(super) fn replacement(ui: &Ui, at: usize, with: String, format: TextFormat) -> Phantom {
    let mut job = LayoutJob::default();
    job.append(&with, 0.0, format);
    Phantom {
        at,
        galley: ui.painter().layout_job(job),
        pill: false,
        replacement: true,
        dropped: false,
        droppable: false,
        peek: false,
        room: (0.0, 0.0),
    }
}

/// Makes room in `job` for each of `replacements` that fits.
///
/// The text after a replacement can wrap onto another row. A replacement is dropped where a wrap would split the
/// replacement from its match, or where the last row has no room for it.
pub(super) fn settle(ui: &Ui, replacements: &mut Vec<Phantom>, job: &mut LayoutJob, text: &str) {
    let (wrap, len) = (job.wrap.max_width, text.chars().count());
    while !replacements.is_empty() {
        let mut led = job.clone();
        lead(&mut led, text, replacements);
        if wrap.is_finite() {
            let galley = ui.fonts_mut(|f| f.layout_job(led.clone()));
            let starts: Vec<usize> = (galley.rows.iter())
                .scan(0, |next, row| {
                    let start = *next;
                    *next += row.char_count_including_newline().0;
                    Some(start)
                })
                .collect();
            let right = galley.rows.last().map_or(0.0, |row| row.rect().right());
            let full = right + trailing(replacements, len) > wrap;
            let count = replacements.len();
            replacements.retain(|p| match p.at < len {
                true => p.at == 0 || starts.binary_search(&p.at).is_err(),
                false => !full,
            });
            if replacements.len() < count {
                continue;
            }
        }
        *job = led;
        return;
    }
}

/// Lays out a hint's `label` in the colors of `ink` and of the language `lang`.
fn label_job(ink: &HintInk, lang: Option<lex::Lang>, label: &str) -> LayoutJob {
    let tokens = match lang.filter(|_| ink.colors_names()) {
        Some(lang) => lex::line(lang, lex::LineState::default(), label).0,
        None => Vec::new(),
    };
    let token_at = |byte| tokens.iter().find(|(range, _)| range.contains(&byte)).map(|(_, t)| *t);
    let mut job = LayoutJob::default();
    for (byte, c) in label.char_indices() {
        let color = ink.of(c, token_at(byte));
        match job.sections.last_mut() {
            Some(last) if last.format.color == color => {
                job.text.push(c);
                last.byte_range.end = ByteIndex(job.text.len());
            }
            _ => job.append(
                c.encode_utf8(&mut [0; 4]),
                0.0,
                TextFormat::simple(FontId::monospace(HINT), color),
            ),
        }
    }
    job
}

/// Narrows the room on either side of each pill in `text` to [`INK`] from the ink next to it.
///
/// `job` lays out `text`.
/// The ink is the glyph next to the pill, or the glyph past a single space. A pill keeps its room next to another
/// phantom, at either end of the line and next to a run of spaces, which can line up columns.
pub(super) fn rooms(ui: &Ui, phantoms: &mut [Phantom], job: &LayoutJob, text: &str) {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let ink = |k: usize| {
        let (byte, c) = chars[k];
        let section =
            job.sections.iter().find(|s| s.byte_range.contains(&egui::text::ByteIndex(byte)));
        let font = section.map_or_else(|| FontId::monospace(CODE), |s| s.format.font_id.clone());
        let galley = ui.painter().layout_no_wrap(c.to_string(), font, Color32::WHITE);
        let glyph = galley.rows.first().and_then(|row| row.glyphs.first()).copied();
        glyph.map(|g| {
            (
                g.uv_rect.offset.x,
                g.advance_width - g.uv_rect.offset.x - g.uv_rect.size.x,
                g.advance_width,
            )
        })
    };
    let space = |k: usize| ink(k).map_or(0.0, |(_, _, advance)| advance);
    // The room beside a pill whose nearest ink is `beyond` past its cell, where `spaced` is the space between them.
    let narrowed =
        |ceiling: f32, beyond: f32, spaced: f32| ceiling.min(INK - beyond).max(-0.5 * spaced);
    for k in 0..phantoms.len() {
        let at = phantoms[k].at;
        if !phantoms[k].pill {
            continue;
        }
        let first = k == 0 || phantoms[k - 1].at != at;
        let last = phantoms.get(k + 1).is_none_or(|p| p.at != at);
        let blanks =
            chars[..at.min(chars.len())].iter().rev().take_while(|(_, c)| *c == ' ').count();
        if first && blanks <= 1 && blanks < at && at <= chars.len() {
            let spaced = if blanks == 1 { space(at - 1) } else { 0.0 };
            // A pill just inside a bracket sits against it, without a margin.
            let opened = blanks == 0 && matches!(chars[at - 1].1, '(' | '[' | '{');
            let ceiling = if opened { 0.0 } else { MARGIN };
            if let Some((_, right, _)) = ink(at - 1 - blanks) {
                phantoms[k].room.0 = narrowed(ceiling, spaced + right, spaced);
            }
        }
        let after = chars.get(at..).unwrap_or_default();
        let blanks = after.iter().take_while(|(_, c)| *c == ' ').count();
        // A space after a pill is margin enough.
        let ceiling = if blanks > 0 { 0.0 } else { MARGIN };
        phantoms[k].room.1 = ceiling;
        if last && blanks <= 1 && at + blanks < chars.len() {
            let spaced = if blanks == 1 { space(at) } else { 0.0 };
            if let Some((left, _, _)) = ink(at + blanks) {
                phantoms[k].room.1 = narrowed(ceiling, spaced + left, spaced);
            }
        }
    }
}

/// Fits the phantoms of each row of `base` within `wrap`.
///
/// A row that is too full gives up its rightmost peek pill first. The row then gives up its rightmost pill, which keeps
/// the hints that come first, such as a name's type before the hints inside the name's value. The paragraph's first pill is never given up. Where the first pill does not
/// fit, the pill drops below the line and the paragraph's other pills go. A dropped hint is then never read next to the
/// hints in the line. A ghost that still does not fit is not drawn, since a ghost that wraps would push the text after the caret onto another row. `base` is the paragraph laid out `wrap` wide
/// with room only for the replacements, of which `len` chars come before the newline.
pub(super) fn fit(phantoms: &mut Vec<Phantom>, base: &Galley, wrap: f32, len: usize) {
    let mut start = 0;
    for (n, placed) in base.rows.iter().enumerate() {
        let last = n + 1 == base.rows.len();
        let end = start + placed.char_count_excluding_newline().0;
        let on = |p: &Phantom| (start..end).contains(&p.at) || last && p.at >= end.min(len);
        loop {
            let roomy = |p: &Phantom| p.replacement && p.at < len;
            let inline = phantoms.iter().filter(|p| on(p) && !p.dropped && !roomy(p));
            let width = placed.rect().right() + inline.map(Phantom::width).sum::<f32>();
            if width <= wrap {
                break;
            }
            let first = phantoms.iter().position(|p| p.pill && p.droppable);
            let row = phantoms.iter().enumerate().filter(|(_, p)| on(p) && p.pill && !p.dropped);
            if let Some((rightmost, _)) = row.max_by_key(|(k, p)| (p.peek, p.at, *k)) {
                if Some(rightmost) == first {
                    let first_pill = phantoms.remove(rightmost);
                    phantoms.retain(|p| !p.pill);
                    let at = phantoms.partition_point(|p| p.at <= first_pill.at);
                    let room = (MARGIN, MARGIN);
                    phantoms.insert(at, Phantom { dropped: true, room, ..first_pill });
                } else {
                    phantoms.remove(rightmost);
                }
            } else if let Some(ghost) =
                phantoms.iter().position(|p| on(p) && !p.pill && !p.replacement)
            {
                phantoms.remove(ghost);
            } else {
                break;
            }
        }
        start += placed.char_count_including_newline().0;
    }
}

/// Makes room in `job` before the char of each phantom kept in the line.
pub(super) fn lead(job: &mut LayoutJob, text: &str, phantoms: &[Phantom]) {
    let len = text.chars().count();
    for phantom in phantoms.iter().filter(|p| !p.dropped && p.at < len) {
        color::lead(job, lex::lines::byte_at(text, phantom.at), phantom.width());
    }
}

/// The room that the phantoms kept in the line take before char `at`.
pub(super) fn gap(phantoms: &[Phantom], at: usize, len: usize) -> f32 {
    let before = phantoms.iter().filter(|p| p.at == at && at < len && !p.dropped);
    before.map(Phantom::width).sum()
}

/// How far the phantoms kept before char `at` reach left over the char before it, and right over char `at`.
pub(super) fn overhang(phantoms: &[Phantom], at: usize, len: usize) -> (f32, f32) {
    let mut before = phantoms.iter().filter(|p| p.at == at && at < len && !p.dropped);
    let left = before.next().map_or((0.0, 0.0), Phantom::overhang);
    let right = before.next_back().map_or(left, Phantom::overhang);
    (left.0, right.1)
}

/// The room that the phantoms kept at the end of a line take after its text.
pub(super) fn trailing(phantoms: &[Phantom], len: usize) -> f32 {
    phantoms.iter().filter(|p| p.at >= len && !p.dropped).map(Phantom::width).sum()
}

/// A phantom placed in the view.
pub(super) struct PlacedPhantom {
    rect: Rect,
    galley: Arc<Galley>,
    pill: bool,
    mark: Option<(Pos2, Arc<Galley>)>,
    /// The color of the selection that it is drawn on.
    shade: Option<Color32>,
}

impl PlacedPhantom {
    /// Sets the phantom on a selection of `color` if `shade` covers its middle.
    pub(super) fn shaded(&mut self, shade: Rect, color: Color32) {
        self.shade = shade.contains(self.rect.center()).then_some(color);
    }
}

/// Places the phantoms on the row `placed`, drawn at `row`.
///
/// The phantoms at the end of the line go on the last row of the line, where `last`. A dropped phantom goes on the
/// row under the paragraph, which starts at `under`, and `drops` is how far right the dropped phantoms already reach.
/// A dropped phantom that would reach past `right` ends at its place instead.
#[expect(clippy::too_many_arguments, reason = "a row's place has several measures")]
pub(super) fn place(
    ui: &Ui,
    phantoms: &[Phantom],
    (placed, row): (&egui::epaint::text::PlacedRow, Rect),
    chars: Range<usize>,
    (len, last): (usize, bool),
    (under, right): (f32, f32),
    drops: &mut f32,
    out: &mut Vec<PlacedPhantom>,
) {
    let t = theme(ui);
    let x = |at: usize| row.left() + placed.x_offset(CharIndex(at - chars.start));
    let mut trailing = 0.0;
    let mut before = (usize::MAX, 0.0);
    for phantom in phantoms {
        let inline = (chars.start..chars.end).contains(&phantom.at) && phantom.at < len;
        let eol = last && phantom.at >= len;
        if !(inline || eol) {
            continue;
        }
        let width = phantom.width();
        let (left, middle) = match (phantom.dropped, eol) {
            (true, _) => {
                let mark = |text: &str| {
                    ui.painter().layout_no_wrap(text.to_string(), FontId::monospace(HINT), t.subtle)
                };
                let middle = under + row.height() * 0.5;
                let at = x(phantom.at.min(chars.end)).max(*drops);
                let (down, up) = (mark(DROPPED), mark(FLIPPED));
                let flipped_mark = at.min(right - up.size().x);
                let flipped = flipped_mark - MARGIN - width;
                let past = at + down.size().x + MARGIN + width > right;
                let (mark, left, mark_left) = match past && flipped >= row.left() {
                    true => (up, flipped, flipped_mark),
                    false => {
                        let left = at + down.size().x + MARGIN;
                        (down, left, at)
                    }
                };
                let mark_at = pos2(mark_left, middle - mark.size().y * 0.5);
                *drops = (left + width).max(mark_left + mark.size().x);
                out.push(at_left(phantom, left, middle, Some((mark_at, mark))));
                continue;
            }
            (false, true) => {
                trailing += width;
                (x(chars.end) + trailing - width, row.center().y)
            }
            (false, false) => {
                // The phantoms at one char share its room in their order.
                let gap = gap(phantoms, phantom.at, len);
                let into = if before.0 == phantom.at { before.1 } else { 0.0 };
                before = (phantom.at, into + width);
                (x(phantom.at) - gap + into, row.center().y)
            }
        };
        let mut placed = at_left(phantom, left, middle, None);
        // A pill at the start of a wrapped row does not reach over the char that ends the row above.
        placed.rect = placed.rect.translate(vec2((row.left() - placed.rect.left()).max(0.0), 0.0));
        out.push(placed);
    }
}

/// Places `phantom` from `left`.
fn at_left(
    phantom: &Phantom,
    left: f32,
    middle: f32,
    mark: Option<(Pos2, Arc<Galley>)>,
) -> PlacedPhantom {
    let inset = if phantom.pill { phantom.room.0 } else { 0.0 };
    let size = match phantom.pill {
        true => vec2(phantom.galley.size().x + 2.0 * PAD, PILL),
        false => phantom.galley.size(),
    };
    let rect = Rect::from_min_size(pos2(left + inset, middle - size.y * 0.5), size);
    PlacedPhantom { rect, galley: phantom.galley.clone(), pill: phantom.pill, mark, shade: None }
}

/// Paints each placed phantom, using [`crate::pill::inlay`] for a pill.
pub(super) fn draw(ui: &Ui, painter: &egui::Painter, placed: Vec<PlacedPhantom>) {
    let t = theme(ui);
    for PlacedPhantom { rect, galley, pill, mark, shade } in placed {
        if let Some((at, mark)) = mark {
            painter.galley(at, mark, t.subtle);
        }
        match pill {
            true => crate::pill::inlay(ui, painter, rect, galley, shade),
            false => painter.galley(rect.min, galley, t.subtle),
        }
    }
}

/// Clips the active argument of `ghost` to the chars `chars` of a row.
pub(super) fn active(ghost: Option<&Ghost>, chars: Range<usize>) -> Option<Range<usize>> {
    let active = ghost?.active.clone()?;
    let (from, to) = (active.start.max(chars.start), active.end.min(chars.end));
    (from < to).then_some(from..to)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Theme, Typehints};

    /// Each run of `label` with the color that it is laid out in.
    fn runs(typehints: Typehints, lang: Option<lex::Lang>, label: &str) -> Vec<(String, Color32)> {
        let job = label_job(&Theme::dark().hint(typehints), lang, label);
        crate::testing::sections(&job).map(|(text, f)| (text.into(), f.color)).collect()
    }

    #[test]
    fn a_sunken_hint_is_one_run_in_subtle() {
        let t = Theme::dark();
        assert_eq!(
            runs(Typehints::Sunken, Some(lex::Lang::Rust), ": Option<Rect>"),
            [(": Option<Rect>".to_string(), t.subtle)]
        );
    }

    #[test]
    fn a_raised_hint_fades_its_punctuation_and_keeps_one_color_for_its_names() {
        let colors = runs(Typehints::Raised, Some(lex::Lang::Rust), ": Option<Rect>");
        let names: Vec<_> = colors.iter().filter(|(text, _)| text.contains("Rect")).collect();
        let (_, colon) = &colors[0];
        assert_eq!(colors[0].0, ":");
        assert_eq!(names.len(), 1);
        assert_ne!(*colon, names[0].1);
        assert_eq!(colors[1].1, Theme::dark().hint(Typehints::Raised).words);
    }

    #[test]
    fn a_colorful_hint_colors_its_types_and_leaves_a_parameter_name_in_the_words() {
        let ink = Theme::dark().hint(Typehints::Colorful);
        let colors = runs(Typehints::Colorful, Some(lex::Lang::Rust), ": Option<Rect>");
        let color =
            |name: &str| colors.iter().find(|(text, _)| text.trim() == name).map(|(_, c)| *c);
        assert_eq!(color("Option"), color("Rect"));
        assert_ne!(color("Option"), Some(ink.words));
        assert_eq!(
            runs(Typehints::Colorful, Some(lex::Lang::Rust), "min:")[0],
            ("min".into(), ink.words)
        );
        assert_eq!(runs(Typehints::Colorful, None, "bool"), [("bool".into(), ink.words)]);
    }
}
