//! The views of a text besides its code.
//!
//! A text offers at most the one that the row of its language names, and the toggle in the tab band turns
//! between its code and that view. Each view is a module of its own that defines one [`Preview`].

use std::path::PathBuf;

use egui::Ui;

use crate::document::{Doc, Text};
use crate::filetype::Kind;
use crate::focus::{Selection, ViewId};
use crate::views::{View, Views};
use crate::window::{Command, Effect, Shared, Window};

/// One view of a text besides its code.
///
/// Two previews with the same command are the same view to a tab, as a Markdown file's document and a TeX file's paper are.
pub(crate) struct Preview {
    /// The command that shows it, such as Show Table.
    pub(crate) command: Command,
    /// The glyph of its half of the toggle in the tab band.
    pub(crate) glyph: &'static str,
    /// The name of its half of the toggle.
    pub(crate) name: &'static str,
    /// Whether a text of its kind offers the view.
    ///
    /// The test runs several times a frame, so it reads at most the first lines of the text.
    pub(crate) offers: fn(&Doc) -> bool,
    /// Whether a tab of the file at a path opens in it rather than in its code.
    pub(crate) opens: fn(&str) -> bool,
    /// Builds the view's state for a text.
    ///
    /// It is none for a notebook's cells, which edit the text, so the window draws them with the notebook's sessions.
    pub(crate) build: Option<Build>,
}

type Build = fn(&Doc, &egui::Context) -> Box<dyn PreviewState>;

/// The window's state for drawing a view of a text.
pub(crate) struct PreviewCtx<'a> {
    /// The path of the text.
    pub(crate) path: &'a str,
    pub(crate) doc: &'a mut Doc,
    /// The state of the tab's views of the text.
    pub(crate) views: &'a mut Views,
    /// The limits and the images of the window.
    pub(crate) shared: &'a mut Shared,
    /// The folder of the workspace around the text.
    pub(crate) folder: PathBuf,
    /// The context of the text, such as the environment that a notebook's kernel starts in.
    pub(crate) context: Option<PathBuf>,
    /// Whether the view's page has the keys on this frame.
    pub(crate) page_keys: bool,
    /// Whether the view takes the keys on this frame.
    pub(crate) focus: bool,
}

/// The state of a view of a text besides its code.
pub(crate) trait PreviewState: View + Send {
    /// Draws the view and returns the effects that the window carries out in order.
    fn show(&mut self, ui: &mut Ui, ctx: PreviewCtx) -> Vec<Effect>;

    /// Returns what it keeps once the text becomes that of `doc`, such as the zoom of an image, or nothing by default.
    fn stale(self: Box<Self>, _doc: &Doc, _ctx: &egui::Context) -> Option<Box<dyn PreviewState>> {
        None
    }

    /// Returns what it keeps where the text of `doc` only grew at its end, such as the rows of a table found so far.
    fn grown(self: Box<Self>, doc: &Doc, ctx: &egui::Context) -> Option<Box<dyn PreviewState>> {
        self.stale(doc, ctx)
    }

    /// Forgets the files that it found in a folder whose files changed on disk.
    fn touched(&mut self) {}

    /// Whether an edit saves the file at once.
    fn saves(&self) -> bool {
        false
    }

    /// Whether the view has a context menu of its own, in place of the tab's.
    fn has_menu(&self) -> bool {
        false
    }

    /// Borrows the selection of the view.
    fn selection<'a>(&'a mut self, text: Text<'a>) -> Option<Box<dyn Selection + 'a>> {
        Some(Box::new(text))
    }
}

/// Checks whether `a` and `b` are the same view to a tab.
pub(crate) fn same(a: Option<&Preview>, b: Option<&Preview>) -> bool {
    a.map(|a| a.command) == b.map(|b| b.command)
}

/// The view that `doc` offers besides its code.
pub(crate) fn offered(doc: &Doc) -> Option<&'static Preview> {
    doc.kind()?.filetype().preview.filter(|preview| (preview.offers)(doc))
}

/// The rendered view that `doc` offers.
pub(crate) fn rendered(doc: &Doc) -> Option<&'static Preview> {
    offered(doc).filter(|preview| preview.build.is_some())
}

/// The view that a tab of the file at `path` opens in.
pub(crate) fn opening(kind: Option<Kind>, path: &str) -> Option<&'static Preview> {
    kind?.filetype().preview.filter(|preview| (preview.opens)(path))
}

impl Window {
    /// Checks whether the text of `view` offers the view that `command` shows.
    ///
    /// The view that the tab shows now is not offered, because the toggle in the tab band already says which it is.
    pub(crate) fn offers_preview(&self, command: Command, view: ViewId) -> bool {
        let Some(tab) = self.tabs.tab_by_id(view) else { return false };
        let Some(doc) = self.tabs.doc_of(tab) else { return false };
        let Some(preview) = offered(doc) else { return false };
        let shown = tab.views.text.shows(doc, tab.preview).map_or(Command::ShowCode, |p| p.command);
        (preview.command == command || command == Command::ShowCode) && command != shown
    }

    /// Shows the text of `view` in the view that `command` shows.
    pub(crate) fn show_view(&mut self, command: Command, view: ViewId) {
        let preview = self.tabs.doc_in(view).and_then(offered).filter(|p| p.command == command);
        if let Some(tab) = self.tabs.tab_mut(view) {
            tab.show_in(preview);
            self.focus.move_to(Some(view));
        }
    }
}
