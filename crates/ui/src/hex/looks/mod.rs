//! The looks of [`crate::Structure`] to mark a file's fields in the hex view and in the tree of fields.
//!
//! Each look is a module of its own that implements [`Look`], and [`look`] picks one.

use std::ops::Range;

use dissect::Field;
use egui::{Color32, Painter};

use super::marks::Marks;
use super::{Column, Columns, ROW};
use crate::Structure;
use crate::theme::Theme;

mod block;
mod boxes;
mod lens;
mod spotlight;
mod zebra;

/// A row of the hex view as a look draws on it.
pub(super) struct Row<'a> {
    pub(super) painter: &'a Painter,
    pub(super) layout: &'a Columns,
    pub(super) t: &'a Theme,
    /// The top of the row's bytes.
    pub(super) y: f32,
    pub(super) row: u64,
    /// Whether the row is pinned to the top of the view, out of its place.
    pub(super) pinned: bool,
}

/// A look is one way to mark the fields.
///
/// Each method has a default that leaves the view as it is.
pub(super) trait Look {
    /// Measures the strip that the look opens under `row`, in points.
    fn strip(&self, _row: u64, _layout: &Columns) -> f32 {
        0.0
    }

    /// Picks the row pinned to the top of the view while the rows from `top` down are in view.
    fn pinned(&self, _top: u64) -> Option<u64> {
        None
    }

    /// Draws under the bytes of a row and its selection.
    fn under(&self, _row: &Row) {}

    /// Changes the `color` of the byte at `at`.
    fn color(&self, _at: u64, color: Color32) -> Color32 {
        color
    }

    /// Draws over a row and the strip under it.
    fn over(&self, _row: &Row) {}

    /// Whether the tree of fields bands the row of `field` like a table's row.
    fn bands(&self, _field: &Field) -> bool {
        false
    }

    /// Whether the tree of fields recedes the row of `field`.
    fn recedes(&self, _field: &Field) -> bool {
        false
    }
}

/// A look that marks nothing, for a file without fields.
struct Plain;

impl Look for Plain {}

/// Picks the look of `fields` for `marks`.
pub(super) fn look(structure: Structure, marks: Option<Marks<'_>>) -> Box<dyn Look + '_> {
    let Some(marks) = marks else { return Box::new(Plain) };
    match structure {
        Structure::Boxes => Box::new(boxes::Boxes(marks)),
        Structure::Spotlight => Box::new(spotlight::Spotlight(marks)),
        Structure::Zebra => Box::new(zebra::Zebra(marks)),
        Structure::Lens => Box::new(lens::Lens { marks }),
    }
}

/// Spans the bytes in row `row`.
fn row_range(row: u64) -> Range<u64> {
    row * ROW..(row + 1) * ROW
}

/// Clips `range` to row `row` and gives the places in the row of its first and last bytes.
fn run(range: &Range<u64>, row: u64) -> Option<(u64, u64)> {
    let bytes = row_range(row);
    let (first, end) = (range.start.max(bytes.start), range.end.min(bytes.end));
    (first < end).then(|| (first - bytes.start, end - 1 - bytes.start))
}
