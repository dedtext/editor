//! The state of one view of a text apart from its [`Doc`], and the text paired with the view that edits it.

use crate::document::Doc;
use crate::document::doc::{line, start};
use crate::focus::{Focused, Selection, TextRanges, ViewId};
use crate::system::clipboard::Content;
use crate::system::{ClipboardResult, Clipping};
use crate::window::quantity;

/// The state of one view of a text apart from its [`Doc`].
#[derive(Clone, Debug)]
pub(crate) struct TextView {
    /// The id that the steps of the history record for the view.
    pub(crate) id: ViewId,
    /// The chars of the anchor and the head.
    pub(crate) selection: (usize, usize),
    /// The lines that had a row on screen when it was last drawn as code, or the lines of the cells that were drawn.
    pub(crate) lines_on_screen: std::ops::Range<usize>,
    /// The line of the first marker until the caret leaves that line.
    pub(crate) pending_marker: Option<usize>,
    /// The version of the text that `selection` describes.
    pub(crate) version: i32,
    /// Whether the view scrolls to the end of the text on its next frame.
    pub(crate) to_end: bool,
}

impl Default for TextView {
    /// A view with an id of its own.
    fn default() -> TextView {
        TextView {
            id: ViewId::next(),
            selection: (0, 0),
            lines_on_screen: 0..0,
            pending_marker: None,
            version: 0,
            to_end: false,
        }
    }
}

impl TextView {
    /// Whether the last frame showed a row of the last line of `text`.
    ///
    /// The empty line after a final line break does not count, so a view that shows the line before it shows the end.
    pub(crate) fn shows_end(&self, text: &ropey::Rope) -> bool {
        let lines = text.len_lines();
        let empty = lines > 1 && text.line(lines - 1).len_chars() == 0;
        let last = lines - 1 - usize::from(empty);
        !self.lines_on_screen.is_empty() && self.lines_on_screen.end > last
    }

    /// Moves the selection through the splices of `doc` by other views since its `version`.
    ///
    /// If the recent edits do not reach back that far, the selection is only kept inside the text. A marker that
    /// another view typed does not keep this view showing code.
    pub(crate) fn catch_up(&mut self, doc: &Doc) {
        if self.version == doc.version() {
            return;
        }
        let mut ends = [self.selection.0, self.selection.1];
        if !doc.moved_since(self.version, &mut ends) {
            ends = ends.map(|end| end.min(doc.text().len_chars()));
        }
        (self.selection, self.pending_marker) = ((ends[0], ends[1]), None);
        self.version = doc.version();
    }
}

/// A text with the view that edits it.
pub(crate) struct Text<'a> {
    pub(crate) doc: &'a mut Doc,
    pub(crate) view: &'a mut TextView,
}

impl<'a> Text<'a> {
    /// Pairs `doc` with `view`.
    pub(crate) fn new(doc: &'a mut Doc, view: &'a mut TextView) -> Text<'a> {
        view.catch_up(doc);
        Text { doc, view }
    }

    pub(crate) fn selection(&self) -> (usize, usize) {
        self.view.selection
    }

    /// Selects `selection`, kept inside the text.
    pub(crate) fn set_selection(&mut self, selection: (usize, usize)) {
        let chars = self.doc.text().len_chars();
        self.view.selection = (selection.0.min(chars), selection.1.min(chars));
    }

    pub(crate) fn set_lines_on_screen(&mut self, lines: std::ops::Range<usize>) {
        self.view.lines_on_screen = lines;
    }
}

impl std::ops::Deref for Text<'_> {
    type Target = Doc;

    fn deref(&self) -> &Doc {
        self.doc
    }
}

impl std::ops::DerefMut for Text<'_> {
    fn deref_mut(&mut self) -> &mut Doc {
        self.doc
    }
}

/// The code view's selection.
impl Selection for Text<'_> {
    fn is_empty(&self) -> bool {
        self.view.selection.0 == self.view.selection.1
    }

    /// Describes the caret's line and column and the selection.
    fn summary(&self) -> Option<String> {
        let (anchor, head) = self.view.selection;
        let text = self.doc.text();
        let at = line(text, head);
        let place = format!("Line {}, Column {}", at + 1, head - start(text, at) + 1);
        let (low, high) = (anchor.min(head), anchor.max(head));
        let lines = line(text, high) - line(text, low) + 1;
        let count = match (high - low, lines) {
            (0, _) => return Some(place),
            (chars, 1) => quantity(chars, "char"),
            (_, lines) => quantity(lines, "line"),
        };
        Some(format!("{place} ({count})"))
    }

    fn select_all(&mut self) {
        self.view.selection = (0, self.doc.text().len_chars());
    }

    fn clear(&mut self) {
        self.view.selection.0 = self.view.selection.1;
    }

    fn text_ranges(&self) -> Option<TextRanges<'_>> {
        let (path, version) = (self.doc.path(), self.doc.version());
        Some(TextRanges { path, version, ranges: vec![self.view.selection] })
    }

    /// Copies the selected text while the page has the keys, and leaves the copy of a focused widget to egui.
    fn copy(&mut self, clipping: &Clipping) -> Option<ClipboardResult> {
        let (anchor, head) = self.view.selection;
        let (low, high) = (anchor.min(head), anchor.max(head));
        if clipping.focused != Focused::Page || low == high {
            return None;
        }
        let text = String::from(self.doc.text().slice(low..high));
        Some(ClipboardResult::Copied { content: Content::Text(text), note: None })
    }
}
