//! The protocol through which every part of the window that can have keyboard focus exposes its selection.

use crate::system::{ClipboardResult, Clipping};

/// Ranges of a document's text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TextRanges<'a> {
    pub(crate) path: &'a str,
    pub(crate) version: i32,
    /// Each range as the anchor and the head, so that a range selected backwards ends before the range starts.
    pub(crate) ranges: Vec<(usize, usize)>,
}

/// Types that describe what a view or the tree selects.
///
/// Every selection gives its summary, answers whether the selection is empty, and selects all or clears. A
/// feature that knows a shape asks for its facet, which a selection of another shape does not have. A selection that
/// takes the clipboard copies, cuts and pastes, and egui gets each event that it does not take.
pub(crate) trait Selection {
    /// Whether it selects nothing.
    fn is_empty(&self) -> bool;

    /// The status line's words for it.
    ///
    /// An empty selection may still say where its caret is, as "Line 3, Column 5" does. The tree has none, because the
    /// status line describes only the active tab.
    fn summary(&self) -> Option<String> {
        None
    }

    /// Selects the whole of what its view or the tree shows.
    fn select_all(&mut self);

    /// Selects nothing, and keeps a caret or a cursor if the view has one.
    fn clear(&mut self);

    /// Lists the selected ranges of a text.
    fn text_ranges(&self) -> Option<TextRanges<'_>> {
        None
    }

    /// Lists the paths of the selected files and folders.
    fn paths(&self) -> Option<Vec<&str>> {
        None
    }

    /// Copies the selection, or returns none where the selection does not take the copy.
    fn copy(&mut self, _: &Clipping) -> Option<ClipboardResult> {
        None
    }

    /// Copies the selection and deletes it through the history.
    fn cut(&mut self, _: &Clipping) -> Option<ClipboardResult> {
        None
    }

    /// Pastes the platform's pasted `text` on it.
    fn paste(&mut self, _: &Clipping, _text: Option<&str>) -> Option<ClipboardResult> {
        None
    }
}
