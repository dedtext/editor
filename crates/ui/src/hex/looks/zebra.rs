//! Zebra stripes on the fields next to the focus.

use super::{Field, Look, Marks, Row, block::block, row_range};

/// The shares of the text color that the two stripes take over the ground.
const STRIPES: [f32; 2] = [0.07, 0.16];

/// The fields of the parent in two greys by turns and the focus outlined in the accent.
pub(super) struct Zebra<'a>(pub(super) Marks<'a>);

impl Look for Zebra<'_> {
    fn under(&self, row: &Row) {
        let parent = self.0.parent;
        // The stripes count from the parent's first field, so that a field keeps its grey from row to row.
        let first =
            parent.children.partition_point(|child| child.range.end <= row_range(row.row).start);
        for (k, field) in parent.children_in(row_range(row.row)).iter().enumerate() {
            block(row, field, Some(row.t.text.gamma_multiply(STRIPES[(first + k) % 2])), None);
        }
    }

    fn over(&self, row: &Row) {
        block(row, self.0.focus, None, Some(row.t.accent));
    }

    /// Whether `field` is a field of the parent whose stripe is the lighter grey.
    fn bands(&self, field: &Field) -> bool {
        let children = &self.0.parent.children;
        let at = children.binary_search_by_key(&field.range.start, |child| child.range.start);
        at.is_ok_and(|k| std::ptr::eq(&children[k], field) && k % 2 == 1)
    }
}
