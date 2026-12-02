//! A lens under rows of the hex view that brackets and names the fields of the parent in each row.

use egui::{Align2, FontId, Stroke, pos2};

use super::{Column, Columns, Field, Look, Marks, ROW, Row, row_range};
use crate::theme::SMALL;

/// The depth of a bracket in points.
const DEPTH: f32 = 5.0;

/// The width of a bracket's lines in points.
const WIDTH: f32 = 1.5;

/// The room in points that a strip takes past the height of a row of bytes.
const ROOM: f32 = 6.0;

/// A strip under the rows that name the fields of the parent.
///
/// A strip opens under each row where a field of the parent starts or ends. The lens pins the first row of the focus
/// while the rest of the focus fills the view.
pub(super) struct Lens<'a> {
    pub(super) marks: Marks<'a>,
}

impl Lens<'_> {
    /// Whether `row` opens a strip.
    fn opens(&self, row: u64) -> bool {
        let bytes = row_range(row);
        let bound = |field: &Field| {
            bytes.contains(&field.range.start) || bytes.contains(&(field.range.end - 1))
        };
        self.marks.parent.children_in(bytes.clone()).iter().any(bound)
    }

    /// Draws the bracket and the name of `field` in the strip of `row` from `y` down.
    fn bracket(&self, row: &Row, field: &Field, y: f32) {
        let bytes = row_range(row.row);
        let (starts, ends) =
            (bytes.contains(&field.range.start), bytes.contains(&(field.range.end - 1)));
        let first = field.range.start.max(bytes.start) - bytes.start;
        let last = field.range.end.min(bytes.end) - 1 - bytes.start;
        let (mut left, mut right) = row.layout.span(Column::Hex, first, last);
        // A bracket that runs on from the row before or into the next has no tick at that end and meets the edge.
        left += if starts { 2.0 } else { 0.0 };
        right -= if ends { 2.0 } else { 0.0 };
        let color = if self.marks.is_focus(field) { row.t.accent } else { row.t.muted };
        let stroke = Stroke::new(WIDTH, color);
        let bottom = y + DEPTH;
        row.painter.hline(left..=right, bottom, stroke);
        for (x, tick) in [(left, starts), (right, ends)] {
            if tick {
                row.painter.vline(x, y..=bottom, stroke);
            }
        }
        let font = FontId::proportional(SMALL);
        let fits = |text: &String| {
            row.painter.layout_no_wrap(text.clone(), font.clone(), color).size().x <= right - left
        };
        if let Some(label) = labels(field, starts, ends).into_iter().find(fits) {
            let at = pos2((left + right) * 0.5, bottom + 1.0);
            row.painter.text(at, Align2::CENTER_TOP, label, font, color);
        }
    }

    /// Draws how far through the focus the cursor is in the text column of the strip at `y`.
    fn through(&self, row: &Row, y: f32) {
        let range = &self.marks.focus.range;
        let share =
            (self.marks.head.saturating_sub(range.start)) * 100 / (range.end - range.start).max(1);
        let font = FontId::proportional(SMALL);
        let room = row.painter.clip_rect().right() - row.layout.text;
        let long = format!("{share}% through · ends at 0x{:X}", range.end - 1);
        let wide = row.painter.layout_no_wrap(long.clone(), font.clone(), row.t.subtle).size().x;
        // A narrow pane drops the end, which the tree names too.
        let note = if wide <= room { long } else { format!("{share}% through") };
        let at = pos2(row.layout.text, y + DEPTH + 1.0);
        row.painter.text(at, Align2::LEFT_TOP, note, font, row.t.subtle);
    }
}

/// Lists the labels of `field` from the longest to the shortest, for a bracket that `starts` and `ends` in its row.
fn labels(field: &Field, starts: bool, ends: bool) -> Vec<String> {
    let Field { name, value, .. } = field;
    let word = value.split_whitespace().next().unwrap_or_default().to_string();
    let label = if value.is_empty() { name.clone() } else { format!("{name} {value}") };
    match (starts, ends) {
        (true, true) => vec![label, name.clone(), word],
        (true, false) => vec![format!("{label} →"), format!("{name} →"), "→".into()],
        (false, true) => vec![format!("← {name}")],
        (false, false) => vec![label, name.clone()],
    }
}

impl Look for Lens<'_> {
    fn strip(&self, row: u64, layout: &Columns) -> f32 {
        if self.opens(row) { layout.row + ROOM } else { 0.0 }
    }

    fn pinned(&self, top: u64) -> Option<u64> {
        let range = &self.marks.focus.range;
        let start = range.start / ROW;
        (start < top && range.end > top * ROW).then_some(start)
    }

    fn over(&self, row: &Row) {
        if !self.opens(row.row) {
            return;
        }
        let y = row.y + row.layout.row + 2.0;
        for field in self.marks.parent.children_in(row_range(row.row)) {
            self.bracket(row, field, y);
        }
        if row.pinned {
            self.through(row, y);
        }
    }
}
