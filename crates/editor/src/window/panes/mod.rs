//! The commands that split the window into two panes.
//!
//! A Preview tab renders the file that the other pane shows, which [`super::Tabs::follow`] keeps up to date.

use super::{Root, Tab, TabContent, Window};
use crate::features::notebook::variables;
use crate::focus::ViewId;
use crate::system::state::LinkedView;
use crate::views::file::downcast;
use crate::views::hex::Binary;
use crate::views::preview;

impl Window {
    /// Whether the tab of `view` can open again in the other pane.
    pub(crate) fn splits(&self, view: ViewId) -> bool {
        let tab = self.tabs.tab_by_id(view);
        let terminal = |tab: &Tab| crate::features::terminal::owns(&tab.path);
        tab.is_some_and(|tab| {
            !tab.preview_tab && (!matches!(tab.content, TabContent::Page) || terminal(tab))
        })
    }

    /// Whether the text of `view` has a rendered view that a Preview tab in the other pane can show.
    pub(crate) fn previews(&self, view: ViewId) -> bool {
        let tab = self.tabs.tab_by_id(view).filter(|tab| !tab.preview_tab);
        tab.and_then(|tab| self.tabs.doc_of(tab)).and_then(preview::rendered).is_some()
    }

    /// Whether the tab of `view` can move to the other pane.
    pub(crate) fn moves(&self, view: ViewId) -> bool {
        let only_tab = self.tabs.panes().len() == 1 && self.tabs.panes()[0].tabs.len() == 1;
        self.tabs.tab_by_id(view).is_some() && !only_tab
    }

    /// Whether the text of `view` is a notebook whose names a Variables tab in the other pane can show.
    pub(crate) fn has_variables(&self, view: ViewId) -> bool {
        let tab = self.tabs.tab_by_id(view).filter(|tab| !tab.preview_tab);
        let doc = tab.and_then(|tab| self.tabs.doc_of(tab));
        doc.is_some_and(|doc| (variables::PREVIEW.offers)(doc))
    }

    /// Whether `view` shows the bytes of a file with fields that a Structure tab in the other pane can list.
    pub(crate) fn has_fields(&self, view: ViewId) -> bool {
        let tab = self.tabs.tab_by_id(view).filter(|tab| !tab.preview_tab);
        let binary = tab.and_then(|tab| tab.content.view()).and_then(downcast::<Binary>);
        binary.is_some_and(Binary::has_fields)
    }

    /// Shows a Structure tab of the bytes of `view` in the other pane.
    ///
    /// The pane keeps the Structure tab that it has, which then follows the bytes. The keys stay with the bytes.
    pub(crate) fn open_fields(&mut self, view: ViewId) {
        if !self.has_fields(view) {
            return;
        }
        let tabs = &mut self.tabs;
        let Some(from) = tabs.pane_of(view) else { return };
        if raise_popped(tabs, LinkedView::Structure) {
            return;
        }
        let to = tabs.other_pane(from);
        let shown = tabs.panes()[to].tabs.iter().find(|tab| tab.lists_fields()).map(Tab::id);
        match shown {
            Some(shown) => tabs.show_view(shown),
            None => {
                let Some(tab) = tabs.tab_by_id(view) else { return };
                let Some(link) = tab.link() else { return };
                tabs.push_to(to, Tab::new_fields(tab.path().clone(), link));
            }
        }
        tabs.follow();
        tabs.forget();
    }

    /// Shows a Preview tab of the text of `view` in the other pane.
    ///
    /// The pane keeps the Preview tab that it has, which then follows the text. The keys stay with the text.
    pub(crate) fn open_preview(&mut self, view: ViewId) {
        let doc = self.tabs.tab_by_id(view).and_then(|tab| self.tabs.doc_of(tab));
        if let Some(preview) = doc.and_then(preview::rendered) {
            self.open_following(view, preview);
        }
    }

    /// Shows a Variables tab of the notebook of `view` in the other pane.
    pub(crate) fn open_variables(&mut self, view: ViewId) {
        if self.has_variables(view) {
            self.open_following(view, &variables::PREVIEW);
        }
    }

    /// Shows a tab of `preview` of the text of `view` in the other pane.
    ///
    /// The pane keeps a tab of that view that it has.
    fn open_following(&mut self, view: ViewId, preview: &'static preview::Preview) {
        let tabs = &mut self.tabs;
        let Some(from) = tabs.pane_of(view) else { return };
        let Some(tab) = tabs.tab_by_id(view) else { return };
        let Some(id) = tab.doc_id() else { return };
        let path = tab.path.clone();
        let kind = match variables::is(Some(preview)) {
            true => LinkedView::Variables,
            false => LinkedView::Preview,
        };
        if raise_popped(tabs, kind) {
            return;
        }
        let to = tabs.other_pane(from);
        let same = |tab: &&Tab| tab.linked_view() == Some(kind);
        match tabs.panes()[to].tabs.iter().find(same).map(Tab::id) {
            Some(shown) => tabs.show_view(shown),
            None => tabs.push_to(to, Tab::new_preview(path, preview, id)),
        }
        tabs.follow();
        tabs.forget();
    }
}

/// Brings the window of a popped-out tab of `kind` to the front in place of opening another, and gives whether one was.
///
/// The popped-out tab then follows the pane with the keys.
fn raise_popped(tabs: &mut super::Tabs, kind: LinkedView) -> bool {
    let popped = tabs.popped_out().into_iter().find(|(tab, _)| tab.linked_view() == Some(kind));
    let Some(view) = popped.map(|(tab, _)| tab.id()) else { return false };
    tabs.raise(view);
    tabs.follow();
    tabs.forget();
    true
}

impl Root {
    /// Opens the file of `view` again in the other pane.
    ///
    /// A text shares its document with the tab of `view`, and any other file is read again. A terminal opens a new
    /// shell in the same folder, since one grid cannot take two sizes.
    pub(crate) fn split_right(&mut self, ctx: &egui::Context, view: ViewId) {
        let window = &mut self.window;
        let Some(from) = window.tabs.pane_of(view) else { return };
        let Some(tab) = window.tabs.tab_by_id(view) else { return };
        if let Some(folder) = self.extensions.terminals.folder_of(&tab.path) {
            let folder = folder.to_path_buf();
            let to = window.tabs.other_pane(from);
            window.tabs.focus(to);
            return self.extensions.terminals.open(window, folder);
        }
        let (path, shown, doc) = (tab.path.clone(), tab.preview, tab.doc_id());
        let to = window.tabs.other_pane(from);
        window.tabs.focus(to);
        if window.tabs.panes()[to].index(&path).is_some() {
            window.tabs.show(&path);
        } else {
            let tab = match doc {
                Some(id) => Tab::new(path, shown, TabContent::Text(id)),
                None => window.load(ctx, &path, true),
            };
            window.tabs.push_to(to, tab);
        }
        window.focus.move_to(window.tabs.active());
    }
}

#[cfg(test)]
mod tests;
