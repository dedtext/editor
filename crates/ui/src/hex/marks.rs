//! The field at the cursor and the fields next to it.

use dissect::Field;

/// The field that a selection is in and the fields next to it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Marks<'a> {
    pub(crate) focus: &'a Field,
    /// The field whose children are the focus and the fields next to it.
    pub(crate) parent: &'a Field,
    /// The byte of the cursor.
    pub(crate) head: u64,
}

impl<'a> Marks<'a> {
    /// Marks the field at `path` of `root`, or none for the root itself.
    pub(crate) fn new(root: &'a Field, path: &[usize], head: u64) -> Option<Marks<'a>> {
        let (&last, up) = path.split_last()?;
        let parent = root.at(up);
        Some(Marks { focus: parent.children.get(last)?, parent, head })
    }

    /// Whether `field` is the focus.
    pub(crate) fn is_focus(&self, field: &Field) -> bool {
        std::ptr::eq(field, self.focus)
    }

    /// Whether every byte of `field` is in the parent.
    pub(crate) fn in_parent(&self, field: &Field) -> bool {
        let parent = &self.parent.range;
        parent.start <= field.range.start && field.range.end <= parent.end
    }
}
