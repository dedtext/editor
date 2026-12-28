//! The part of the window that has keyboard focus and the rules for it.
//!
//! egui knows only which of its widgets has the focus. The window adds the palette, the tree's selection and the page
//! of the tab shown, and [`Focused::find`] ranks them all in one place.

mod selection;
#[cfg(test)]
mod tests;

use std::ops::Range;

pub(crate) use selection::{Selection, TextRanges};

use crate::document::doc::Position;

/// The process-unique id of one view of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ViewId(u64);

impl ViewId {
    /// An id that no other view has.
    pub(crate) fn next() -> ViewId {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        ViewId(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }
}

/// The part of the window that has keyboard focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Focused {
    /// A modal is open over the window, and its own widgets take the keys.
    Modal,
    /// A menu or another popup is open.
    Menu,
    /// The palette is open.
    Palette,
    /// A widget of egui has the focus.
    Widget,
    /// The tree has a selection, and none of the parts above has taken keyboard focus from it.
    Tree,
    /// The page of the tab shown has keyboard focus.
    Page,
}

/// The history that ⌘Z and ⇧⌘Z take back and make again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UndoTarget {
    /// The workspace's history.
    Workspace,
    /// The history of the image shown.
    Image,
    /// The history of the text that the page renders, such as an SVG shown as its image.
    Text,
    /// The history of the widget that has keyboard focus, such as a text, or none.
    Widget,
}

/// The history of what the page shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PageHistory {
    /// An image that the page edits, such as a photo turned or cropped.
    Image,
    /// A text that the page renders.
    Text,
    /// None of its own, such as a page of a search's matches.
    Nothing,
}

impl Focused {
    /// Finds which part of the window has keyboard focus on this frame.
    pub(crate) fn find(
        ctx: &egui::Context,
        palette_open: bool,
        tree_has_selection: bool,
    ) -> Focused {
        let (focused, modal) =
            ctx.memory(|m| (m.focused().is_some(), m.top_modal_layer().is_some()));
        match () {
            () if modal => Focused::Modal,
            () if egui::Popup::is_any_open(ctx) => Focused::Menu,
            () if palette_open => Focused::Palette,
            () if focused => Focused::Widget,
            () if tree_has_selection => Focused::Tree,
            () => Focused::Page,
        }
    }

    /// Returns the history that an undo takes back.
    ///
    /// An undo in the tree takes back the workspace's newest action. An undo on the page takes back an edit of the
    /// image shown, or of the text that the page renders. A page without a history of its own, such as a search's,
    /// takes back the workspace's action.
    pub(crate) fn undo_target(self, page: PageHistory) -> UndoTarget {
        match (self, page) {
            (Focused::Tree, _) => UndoTarget::Workspace,
            (Focused::Page, PageHistory::Image) => UndoTarget::Image,
            (Focused::Page, PageHistory::Text) => UndoTarget::Text,
            (Focused::Page, PageHistory::Nothing) => UndoTarget::Workspace,
            (Focused::Modal | Focused::Menu | Focused::Palette | Focused::Widget, _) => {
                UndoTarget::Widget
            }
        }
    }
}

/// The view that takes keyboard focus once it is drawn.
#[derive(Default)]
pub(crate) struct PendingFocus {
    /// The view that takes keyboard focus once it is drawn.
    pending: Option<ViewId>,
    /// Whether the sidebar has keyboard focus or had it before an overlay opened.
    in_sidebar: bool,
}

impl PendingFocus {
    /// Moves keyboard focus to `view` once the view is drawn, or keeps the focus if `view` is `None`.
    pub(crate) fn move_to(&mut self, view: Option<ViewId>) {
        self.pending = view;
    }

    /// Moves keyboard focus from a closed tab to `view` unless the sidebar has the focus.
    pub(crate) fn move_from_closed(&mut self, view: Option<ViewId>) {
        if !self.in_sidebar {
            self.move_to(view);
        }
    }

    /// Records whether the sidebar has keyboard focus on this frame.
    ///
    /// A view that is yet to take the focus counts as having it.
    pub(crate) fn track_sidebar(
        &mut self,
        focused: Focused,
        tree_has_selection: bool,
        filter_focused: bool,
    ) {
        self.in_sidebar = self.pending.is_none()
            && match focused {
                Focused::Tree => true,
                Focused::Widget => filter_focused,
                Focused::Page => false,
                Focused::Modal | Focused::Menu | Focused::Palette => {
                    self.in_sidebar && tree_has_selection
                }
            };
    }

    /// Keeps the pending focus only if it goes to the shown view `view`.
    pub(crate) fn keep_for(&mut self, view: Option<ViewId>) {
        self.pending.take_if(|pending| Some(*pending) != view);
    }

    /// Returns whether `view` takes keyboard focus on this frame.
    ///
    /// The focus waits out a frame with a click, because egui takes the focus from a widget that a click misses.
    /// It also waits while a modal blocks the view, such as on the frame that closes the modal, because egui drops
    /// the focus of a widget behind a modal.
    pub(crate) fn takes(&mut self, ctx: &egui::Context, view: ViewId) -> bool {
        let modal = ctx.memory(|m| m.top_modal_layer().is_some());
        if modal || ctx.input(|i| i.pointer.any_click()) {
            return false;
        }
        self.pending.take_if(|pending| *pending == view).is_some()
    }

    /// Forgets the pending focus.
    pub(crate) fn forget(&mut self) {
        self.pending = None;
    }
}

/// The place that a text view selects and scrolls to once it is drawn.
///
/// Its columns count chars where its flag is true, and the units of the file's server otherwise.
#[derive(Default)]
pub(crate) struct PendingReveal(pub(crate) Option<(ViewId, Range<Position>, bool)>);

impl PendingReveal {
    /// Reveals `range` in `view` once the view is drawn.
    pub(crate) fn request(&mut self, view: Option<ViewId>, range: Range<Position>, chars: bool) {
        self.0 = view.map(|view| (view, range, chars));
    }
}

/// Derives the id of the scope that the code view `view` draws in.
pub(crate) fn code_view(view: ViewId) -> egui::Id {
    egui::Id::unique(("code", view))
}

/// Derives the id of the text widget of the code view `view`.
pub(crate) fn code_text(view: ViewId) -> egui::Id {
    code_view(view).with("code")
}

/// Removes keyboard focus from whichever widget of egui has the focus.
pub(crate) fn unfocus_widgets(ctx: &egui::Context) {
    ctx.memory_mut(|m| m.focused().map(|id| m.surrender_focus(id)));
}
