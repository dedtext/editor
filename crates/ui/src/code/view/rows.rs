//! The rows of a text that are on screen.

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use egui::epaint::text::PlacedRow;
use egui::text::CharIndex;
use egui::{
    Align2, Color32, FontId, Galley, Id, Painter, Pos2, Rect, Response, Sense, Shape, Ui, pos2,
    vec2,
};
use ropey::Rope;

use super::{Paragraph, chip_words, containing, deletion_at};
use crate::Theme;
use crate::code::color::{self, Literal};
use crate::code::inlay::{self, PlacedPhantom};
use crate::code::{
    Change, CodeEditor, Explanation, LineKey, blanks, dotted, face, inset, key, numbered, ruled,
    squiggled,
};
use crate::theme::SMALL;

/// The parts of a view that its rows are drawn from.
pub(super) struct Rows<'a> {
    pub(super) id: Id,
    pub(super) t: Theme,
    pub(super) painter: &'a Painter,
    pub(super) editor: &'a CodeEditor,
    pub(super) text: &'a Rope,
    pub(super) rect: Rect,
    /// The left edge of the text.
    pub(super) left: f32,
    /// The width of a space.
    pub(super) space: f32,
    /// The width of the scrollbar's track.
    pub(super) bar: f32,
    /// The levels of indent of the lines from `above`.
    pub(super) levels: &'a [usize],
    pub(super) above: usize,
    pub(super) changes: &'a [Change],
    /// The first line of a pinned change that only adds lines.
    pub(super) added_line: Option<usize>,
    /// The line that the caret's band is on.
    pub(super) caret_line: Option<usize>,
    pub(super) selection: Range<usize>,
    /// The color of the selection.
    pub(super) selected: Color32,
    /// The findings that each line's chip says.
    pub(super) findings: &'a BTreeMap<usize, Vec<(Color32, &'a Explanation)>>,
}

/// The chip after a line that says the line's findings.
pub(super) struct Chip<'a> {
    pub(super) line: usize,
    pub(super) rect: Rect,
    pub(super) galley: Arc<Galley>,
    pub(super) color: Color32,
    pub(super) whys: &'a [(Color32, &'a Explanation)],
}

/// The end of a band whose block or status is drawn under or after its last row.
pub(super) struct BandEnd {
    /// The index among [`CodeEditor::bands`].
    pub(super) band: usize,
    pub(super) row: Rect,
    pub(super) bottom: f32,
    /// How far right the row is taken.
    pub(super) reach: f32,
}

/// A row on screen of the lines of a change.
#[derive(Clone, Copy)]
pub(super) struct ChangedRow {
    pub(super) change: usize,
    pub(super) rect: Rect,
    /// Whether the row is the first of the change's rows, and whether it is the last.
    pub(super) ends: (bool, bool),
}

/// The shapes and controls of the rows on screen.
#[derive(Default)]
pub(super) struct RowParts<'a> {
    /// The bands under the numbers and keys.
    pub(super) behind: Vec<Shape>,
    /// The guides and selections under the text.
    pub(super) behind_text: Vec<Shape>,
    pub(super) waves: Vec<Shape>,
    /// The text drawn between chars.
    pub(super) phantoms: Vec<PlacedPhantom>,
    /// Each color's swatch with the chars of its color.
    pub(super) swatches: Vec<(Rect, Range<usize>, Literal)>,
    pub(super) chips: Vec<Chip<'a>>,
    pub(super) band_ends: Vec<BandEnd>,
    /// Each key with its line. A right click on the key opens the line's menu.
    pub(super) keys: Vec<(usize, Response)>,
    /// The line of the key clicked this frame.
    pub(super) keyed: Option<usize>,
    /// The line of the key whose own menu a click opened this frame.
    pub(super) menu_key: Option<usize>,
    /// Each row of a change with the change.
    pub(super) changed_rows: Vec<ChangedRow>,
    /// Each deletion with the boundary that it is on.
    pub(super) wedges: Vec<(usize, f32)>,
    /// The first row of the change at [`Rows::added_line`]. The row takes the change's revert key.
    pub(super) added_row: Option<Rect>,
}

/// A row on screen.
struct Row<'a> {
    paragraph: &'a Paragraph,
    pos: Pos2,
    placed: &'a PlacedRow,
    rect: Rect,
    /// The rect with the room under the paragraph's last row.
    full: Rect,
    /// The place of the row in its paragraph.
    n: usize,
    chars: Range<usize>,
    /// Whether the row ends its line.
    last: bool,
    /// The index of the band that its line is in.
    band: Option<usize>,
    /// The width of the phantoms after its last char.
    trailing: f32,
}

impl Row<'_> {
    fn line(&self) -> usize {
        self.paragraph.line
    }

    /// Whether the row starts its line.
    fn starts(&self) -> bool {
        self.n == 0 && self.paragraph.first
    }

    fn x(&self, at: usize) -> f32 {
        self.rect.left() + self.placed.x_offset(CharIndex(at - self.chars.start))
    }

    /// Measures the room that phantoms take before the char `at`.
    fn gap(&self, at: usize) -> f32 {
        self.paragraph.gap(at - self.paragraph.chars)
    }

    /// Counts the chars of the paragraph before the row.
    fn offset(&self) -> usize {
        self.chars.start - self.paragraph.chars
    }
}

impl<'a> Rows<'a> {
    /// Draws the numbers and keys of `paragraphs`, and gathers what goes under and over their text.
    pub(super) fn draw(&self, ui: &Ui, paragraphs: &[(Paragraph, Pos2)]) -> RowParts<'a> {
        let visible = self.rect.intersect(ui.clip_rect()).y_range();
        let mut out = RowParts::default();
        for (paragraph, pos) in paragraphs {
            let mut chars = paragraph.chars;
            // How far right the hints dropped below the paragraph reach.
            let mut drops = f32::NEG_INFINITY;
            let band = self.editor.bands.iter().position(|b| b.lines.contains(&paragraph.line));
            for (n, placed) in paragraph.galley.rows.iter().enumerate() {
                let rect = placed.rect().translate(pos.to_vec2());
                let (start, end) = (chars, chars + placed.char_count_excluding_newline().0);
                chars += placed.char_count_including_newline().0;
                let last = n + 1 == paragraph.galley.rows.len() && paragraph.last;
                let full = match last {
                    true => {
                        rect.with_max_y(rect.bottom() + paragraph.dropped_room + paragraph.below)
                    }
                    false => rect,
                };
                if !visible.intersects(full.y_range()) {
                    continue;
                }
                let trailing = match last {
                    true => inlay::trailing(&paragraph.phantoms, paragraph.len),
                    false => 0.0,
                };
                let (pos, chars) = (*pos, start..end);
                let row =
                    Row { paragraph, pos, placed, rect, full, n, chars, last, band, trailing };
                self.changes(&row, &mut out);
                self.ground(&row, &mut out);
                let shade = self.selection(&row, &mut out);
                self.underlines(&row, &mut out);
                self.phantoms(ui, &row, shade, &mut drops, &mut out);
                self.swatches(&row, &mut out);
                if row.starts() {
                    self.gutter(ui, &row, &mut out);
                }
                if row.last {
                    self.line_end(ui, &row, &mut out);
                }
            }
        }
        out
    }

    /// Gathers where the changes and deletions of the row show.
    fn changes(&self, row: &Row, out: &mut RowParts) {
        let line = row.line();
        if let Some(k) = containing(self.changes, line) {
            let lines = &self.changes[k].lines;
            let first = row.starts() && line == lines.start;
            let last = row.last && line + 1 == lines.end;
            out.changed_rows.push(ChangedRow { change: k, rect: row.rect, ends: (first, last) });
        }
        if let Some(k) = deletion_at(self.changes, 0).filter(|_| row.starts() && line == 0) {
            out.wedges.push((k, row.rect.top()));
        }
        if let Some(k) = deletion_at(self.changes, line + 1).filter(|_| row.last) {
            out.wedges.push((k, row.full.bottom()));
        }
        if row.starts() && self.added_line == Some(line) {
            out.added_row = Some(row.rect);
        }
    }

    /// Fills the bands behind the row and rules its indent guides.
    fn ground(&self, row: &Row, out: &mut RowParts) {
        let t = &self.t;
        let caret_band = self.caret_line == Some(row.line());
        // The caret's band is blended over a conflict's.
        let filled = match row.paragraph.side.and_then(|side| t.conflict(side)) {
            Some(side) if caret_band => Some(side.lerp_to_gamma(t.text, 0.05)),
            Some(side) => Some(side),
            None => caret_band.then(|| t.current_line()),
        };
        if let Some(filled) = filled {
            let band = Rect::from_x_y_ranges(self.rect.x_range(), row.rect.y_range());
            out.behind.push(Shape::rect_filled(band, 0.0, filled));
        }
        if row.band.is_some_and(|k| self.editor.bands[k].current) {
            let x = self.rect.left()..=self.rect.left() + t.gap * 0.5;
            let mark = Rect::from_x_y_ranges(x, row.full.y_range());
            out.behind.push(Shape::rect_filled(mark, 0.0, t.accent));
        }
        let level = self.levels.get(row.line() - self.above).copied().unwrap_or(0);
        let width = self.editor.rules.width;
        ruled(&mut out.behind_text, t, row.pos.x, (level * width, width), self.space, row.rect);
    }

    /// Shades the selection on the row and marks its blanks, and returns the box of the shade.
    fn selection(&self, row: &Row, out: &mut RowParts) -> Option<Rect> {
        let (low, high) = (self.selection.start, self.selection.end);
        let (start, end) = (row.chars.start, row.chars.end);
        // A selection that goes on past the line covers the hints at its end and its newline, a space wide.
        let mut shaded = None;
        let (a, b) = (low.max(start), high.min(end));
        if low < high && a <= b && (a < b || high > end && row.last) {
            let tail = if high > end && row.last { row.trailing + self.space } else { 0.0 };
            // A selection that ends at a char that phantoms come before stops before them.
            let right = row.x(b) - row.gap(b);
            // One that comes from before the row covers the phantoms before its first char.
            let before = if low < a { row.gap(a) } else { 0.0 };
            let left = row.x(a) - before;
            let shade = Rect::from_x_y_ranges(left..=right.max(left) + tail, row.rect.y_range());
            shaded = Some(shade);
            out.behind_text.push(Shape::rect_filled(shade, 0.0, self.selected));
        }
        let marked = match self.editor.whitespace {
            true => start..end,
            false if low < high => low.max(start)..high.min(end).max(low.max(start)),
            false => start..start,
        };
        if !marked.is_empty() {
            let cell = |c: usize| (row.x(c), row.x(c + 1) - row.gap(c + 1));
            let chars = self.text.chars_at(marked.start).zip(marked).map(|(c, at)| (c, cell(at)));
            blanks(&mut out.behind_text, &self.t, (row.rect, self.space), chars);
        }
        shaded
    }

    /// Squiggles the findings, underlines the ghost's part of the text and dots what the caller points at.
    fn underlines(&self, row: &Row, out: &mut RowParts) {
        let paragraph = row.paragraph;
        let reach = |at: usize| {
            let (left, right) = paragraph.overhang(at);
            (paragraph.gap(at) + left, right)
        };
        let rooms: (&dyn Fn(usize) -> (f32, f32), f32) = (&reach, row.trailing);
        squiggled(&mut out.waves, &paragraph.marks, row.placed, row.rect, row.offset(), rooms);
        if let Some(active) = inlay::active(self.editor.ghost.as_ref(), row.chars.clone()) {
            let (left, right) = (row.x(active.start), row.x(active.end) - row.gap(active.end));
            let bottom = row.rect.bottom();
            crate::squiggle::shapes(&mut out.waves, left, right, bottom, self.t.accent);
        }
        let pointing = (&paragraph.pointing[..], self.t.warn);
        dotted(&mut out.waves, pointing, row.placed, row.rect, row.offset());
    }

    /// Places the text drawn between the row's chars.
    ///
    /// The text is on the selection where `shade` covers it.
    fn phantoms(
        &self,
        ui: &Ui,
        row: &Row,
        shade: Option<Rect>,
        drops: &mut f32,
        out: &mut RowParts,
    ) {
        let paragraph = row.paragraph;
        let under = row.pos.y + paragraph.galley.rect.bottom();
        let count = out.phantoms.len();
        inlay::place(
            ui,
            &paragraph.phantoms,
            (row.placed, row.rect),
            row.offset()..row.chars.end - paragraph.chars,
            (paragraph.len, row.last),
            (under, self.rect.right() - 4.0),
            drops,
            &mut out.phantoms,
        );
        if let Some(shade) = shade {
            out.phantoms[count..].iter_mut().for_each(|p| p.shaded(shade, self.selected));
        }
    }

    /// Places the swatches of the colors that start on the row and are not scrolled under the gutter.
    fn swatches(&self, row: &Row, out: &mut RowParts) {
        let paragraph = row.paragraph;
        for (within, literal) in &paragraph.swatches {
            let chars = paragraph.chars + within.start..paragraph.chars + within.end;
            if !row.chars.contains(&chars.start) {
                continue;
            }
            let x = row.x(chars.start);
            if x >= self.left {
                let square = color::swatch_rect(x, row.rect.center().y);
                out.swatches.push((square, chars, literal.clone()));
            }
        }
    }

    /// Draws the number and the key of the line that the row starts.
    fn gutter(&self, ui: &Ui, row: &Row, out: &mut RowParts) {
        let (t, line) = (&self.t, row.line());
        let plain = if self.caret_line == Some(line) { t.text } else { t.muted };
        let first = self.editor.within.map_or(0, |(first, _)| first);
        let at = pos2(self.left, row.rect.center().y);
        numbered(self.painter, t, at, first + line, row.paragraph.wrong.unwrap_or(plain));
        // A block's caller draws its keys itself, by `line_key`.
        // The revert key of a change that adds lines takes the place of the first line's key.
        if self.editor.within.is_some() || self.added_line == Some(line) {
            return;
        }
        let on_line = |k: &&LineKey| k.line == line;
        let Some(found) = self.editor.keys.iter().find(on_line) else { return };
        let x = self.rect.left() + inset(ui).x;
        let square = crate::layout::square(x, row.rect.center().y, key(t));
        let pressed = ui.interact(square, self.id.with(("key", line)), Sense::click());
        out.keys.push((line, pressed.clone()));
        // A key with `menu` set opens its menu on a click, as a right click does.
        let clicked = face(ui, square, pressed, found).clicked();
        if clicked && !found.menu {
            out.keyed = Some(line);
        } else if clicked {
            out.menu_key = Some(line);
        }
    }

    /// Places the block and the chip of the line that the row ends.
    fn line_end(&self, ui: &Ui, row: &Row, out: &mut RowParts<'a>) {
        let (t, line, paragraph) = (&self.t, row.line(), row.paragraph);
        let ended = row.band.filter(|&k| self.editor.bands[k].lines.end == line + 1);
        if let Some(band) = ended {
            // The keys that a caller draws over the first row take its room too, as the text would.
            let keyed = line == 0 && row.n == 0 && self.editor.first_room > 0.0;
            let reach = if keyed { self.rect.right() } else { row.rect.right() };
            // The block goes under the hints dropped below the line.
            let above = row.rect.with_max_y(row.rect.bottom() + paragraph.dropped_room);
            out.band_ends.push(BandEnd { band, row: above, bottom: row.full.bottom(), reach });
        }
        // A line's chip sits a space and a gap past its text, and is left out where it does not fit whole.
        let Some(whys) = self.findings.get(&line).filter(|_| paragraph.side.is_none()) else {
            return;
        };
        // A chip of a stale finding is faded, words and pill alike.
        let color = if whys[0].1.stale { t.stale(whys[0].0) } else { whys[0].0 };
        let from = row.x(row.chars.end) + self.space + t.gap + row.trailing;
        // It stops short of the scroll bar, and of the room that a block or a run's status keeps at the right.
        let status = ended.is_some_and(|k| self.editor.bands[k].status.is_some());
        let room = if self.editor.within.is_some() || status { t.row * 6.0 } else { 0.0 };
        let reach = self.rect.right() - self.bar - t.gap * 0.5 - room;
        let galley = ui.painter().layout_no_wrap(chip_words(whys), FontId::monospace(SMALL), color);
        // The pill is inset from the line's box, reaching neither the band's edge nor the next line's text.
        let size = vec2(galley.size().x + t.gap, row.rect.height() - t.gap * 0.5);
        let rect = Align2::LEFT_CENTER.anchor_size(pos2(from, row.rect.center().y), size);
        if rect.right() <= reach && rect.left() >= self.left {
            out.chips.push(Chip { line, rect, galley, color, whys });
        }
    }
}
