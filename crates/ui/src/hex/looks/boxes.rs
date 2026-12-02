//! Boxes around the fields next to the focus.

use super::{Look, Marks, Row, block::block, row_range};

/// A block outlined in `subtle` around each field of the parent, and one in the accent around the focus.
pub(super) struct Boxes<'a>(pub(super) Marks<'a>);

impl Look for Boxes<'_> {
    fn over(&self, row: &Row) {
        for field in self.0.parent.children_in(row_range(row.row)) {
            let color = if self.0.is_focus(field) { row.t.accent } else { row.t.subtle };
            block(row, field, None, Some(color));
        }
    }
}
