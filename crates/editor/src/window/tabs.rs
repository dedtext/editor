//! The panes of the window.

use std::collections::HashMap;
use std::ops::Deref;

use super::{Tab, TabContent};
use crate::document::store::DocumentStore;
use crate::document::{Doc, DocId, Text};
use crate::features::notebook::{table, variables};
use crate::filetype::Kind;
use crate::focus::{Selection, ViewId};
use crate::system::Revision;
use crate::workspace::FilePath;

/// One pane of the window.
#[derive(Default)]
pub(crate) struct Pane {
    pub(crate) tabs: Vec<Tab>,
    /// The view of the tab shown.
    pub(crate) active: Option<ViewId>,
    /// The window of a popped-out tab.
    pub(crate) popout: Option<Popout>,
}

/// The window of its own that a tab shows in, while the tab belongs to the window that it left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Popout {
    pub(crate) viewport: egui::ViewportId,
    /// Where the window opens on the screen, in points.
    pub(crate) at: Option<egui::Pos2>,
    /// The size that the window opens at, in points.
    pub(crate) size: egui::Vec2,
}

impl Pane {
    /// Passes over a Preview tab of `path`, so that opening `path` shows its code rather than its render.
    pub(crate) fn index(&self, path: &str) -> Option<usize> {
        self.tabs.iter().position(|t| t.path == path && !t.preview_tab)
    }

    /// The tab shown.
    pub(crate) fn active_tab(&self) -> Option<&Tab> {
        self.tabs.iter().find(|t| Some(t.id()) == self.active)
    }

    pub(crate) fn active_index(&self) -> Option<usize> {
        self.tabs.iter().position(|t| Some(t.id()) == self.active)
    }
}

/// The panes of the window side by side.
///
/// The list keeps every pane of the window before every popped-out pane. Only the window's own panes deref.
pub(crate) struct Panes {
    list: Vec<Pane>,
}

impl Panes {
    /// Counts the leading panes of the list that are in the window.
    fn docked(&self) -> usize {
        self.list.iter().take_while(|pane| pane.popout.is_none()).count()
    }
}

impl Default for Panes {
    fn default() -> Self {
        Panes { list: vec![Pane::default()] }
    }
}

impl Deref for Panes {
    type Target = [Pane];

    fn deref(&self) -> &[Pane] {
        &self.list[..self.docked()]
    }
}

/// The open tabs of every pane.
///
/// A tab of a text refers to its document in `documents`, which frees a document once no tab refers to it.
#[derive(Default)]
pub(crate) struct Tabs {
    panes: Panes,
    /// The index in `panes` of the pane that has the keys.
    focused: usize,
    /// The pane that a command gave the keys to since [`Tabs::take_keys_pane`].
    keys_pane: Option<usize>,
    pub(crate) documents: DocumentStore,
    /// The views of the tabs as they were shown, latest first.
    pub(crate) recent: Vec<ViewId>,
    /// The tabs taken away that the window has not let go of yet.
    pub(crate) closed: Vec<ClosedTab>,
    /// The count of the tabs put in, taken away or moved to another path.
    changes: Revision,
    /// The popped-out window to bring to the front on the next frame.
    pub(crate) raising: Option<egui::ViewportId>,
}

/// A tab taken away.
pub(crate) struct ClosedTab {
    pub(crate) tab: Tab,
    pub(crate) doc: Option<Doc>,
}

impl Tabs {
    /// The pane that has the keys.
    pub(crate) fn focused_pane(&self) -> &Pane {
        &self.panes.list[self.focused]
    }

    pub(crate) fn panes(&self) -> &Panes {
        &self.panes
    }

    fn focused_pane_mut(&mut self) -> &mut Pane {
        &mut self.panes.list[self.focused]
    }

    /// Looks up the path that the focused pane's tab shows.
    pub(crate) fn active_path(&self) -> Option<&FilePath> {
        self.active_tab().map(|t| &t.path)
    }

    /// Shows the tab of `path` in the focused pane.
    pub(crate) fn show(&mut self, path: &str) {
        let pane = self.focused_pane_mut();
        pane.active = pane.index(path).map(|at| pane.tabs[at].id());
    }

    /// Yields the tabs of every pane, pane by pane.
    pub(crate) fn iter(&self) -> impl Iterator<Item = &Tab> {
        self.panes.list.iter().flat_map(|pane| &pane.tabs)
    }

    pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = &mut Tab> {
        self.panes.list.iter_mut().flat_map(|pane| &mut pane.tabs)
    }

    pub(crate) fn contains(&self, path: &str) -> bool {
        self.iter().any(|t| t.path == path)
    }

    /// The tab whose view is `view`.
    pub(crate) fn tab_by_id(&self, view: ViewId) -> Option<&Tab> {
        self.iter().find(|t| t.id() == view)
    }

    /// Maps `view` to the path of its tab.
    pub(crate) fn path(&self, view: ViewId) -> Option<&FilePath> {
        self.tab_by_id(view).map(Tab::path)
    }

    /// Picks the tab of `path` in the focused pane first and a Preview tab last.
    pub(crate) fn tab(&self, path: &str) -> Option<&Tab> {
        let others = (0..self.panes.len()).filter(|&k| k != self.focused);
        let order: Vec<usize> = std::iter::once(self.focused).chain(others).collect();
        let find = |preview_tab: bool| {
            let mut panes = order.iter().map(|&k| &self.panes.list[k]);
            panes.find_map(|pane| {
                pane.tabs.iter().find(|t| t.path == path && t.preview_tab == preview_tab)
            })
        };
        find(false).or_else(|| find(true))
    }

    pub(crate) fn tab_mut(&mut self, view: ViewId) -> Option<&mut Tab> {
        self.iter_mut().find(|t| t.id() == view)
    }

    /// The document that `tab` shows.
    pub(crate) fn doc_of(&self, tab: &Tab) -> Option<&Doc> {
        tab.doc_id().and_then(|id| self.documents.get(id))
    }

    /// The document that the tab of `view` shows.
    pub(crate) fn doc_in(&self, view: ViewId) -> Option<&Doc> {
        self.doc_of(self.tab_by_id(view)?)
    }

    pub(crate) fn doc(&self, path: &str) -> Option<&Doc> {
        self.documents.id(path).and_then(|id| self.documents.get(id))
    }

    /// Detects the kind of the file of `path`.
    pub(crate) fn kind(&self, path: &str) -> Option<Kind> {
        self.doc(path).map_or_else(|| Kind::detect(path, ""), Doc::kind)
    }

    /// Pins the transient tab whose view is `view`.
    pub(crate) fn typed(&mut self, view: ViewId) {
        if let Some(tab) = self.tab_mut(view) {
            tab.transient = false;
        }
    }

    pub(crate) fn doc_mut(&mut self, path: &str) -> Option<&mut Doc> {
        self.documents.id(path).and_then(|id| self.documents.get_mut(id))
    }

    /// Requests a save of the file of `path`.
    pub(crate) fn save(&mut self, ctx: &egui::Context, path: &str) {
        if let Some(doc) = self.doc_mut(path) {
            doc.ask_save();
            ctx.request_repaint();
        }
    }

    /// The tab whose view is `view` with the document that the tab shows.
    pub(crate) fn tab_doc_mut(&mut self, view: ViewId) -> Option<(&mut Tab, Option<&mut Doc>)> {
        let Tabs { panes, documents, .. } = self;
        let tab = panes.list.iter_mut().flat_map(|pane| &mut pane.tabs).find(|t| t.id() == view)?;
        let doc = tab.doc_id().and_then(|id| documents.get_mut(id));
        Some((tab, doc))
    }

    /// Borrows the selection of `view`.
    pub(crate) fn selection(&mut self, view: ViewId) -> Option<Box<dyn Selection + '_>> {
        let (tab, doc) = self.tab_doc_mut(view)?;
        tab.selection(doc)
    }

    /// The text that `view` shows with the state of the view.
    pub(crate) fn text_mut(&mut self, view: ViewId) -> Option<Text<'_>> {
        let (tab, doc) = self.tab_doc_mut(view)?;
        Some(Text::new(doc?, &mut tab.views.text))
    }

    /// Borrows the text of `path` with the state of one view of the file.
    ///
    /// Every other view catches up with a change of the text once the view is next paired with the text.
    pub(crate) fn text(&mut self, path: &str) -> Option<Text<'_>> {
        let view = self.tab(path)?.id();
        self.text_mut(view)
    }

    /// Each tab in order with the document that it is the first to show.
    pub(crate) fn tabs_docs_mut(&mut self) -> impl Iterator<Item = (&mut Tab, Option<&mut Doc>)> {
        let Tabs { panes, documents, .. } = self;
        let mut docs: HashMap<DocId, &mut Doc> = documents.iter_mut().collect();
        panes.list.iter_mut().flat_map(|pane| &mut pane.tabs).map(move |tab| {
            let doc = tab.doc_id().and_then(|id| docs.remove(&id));
            (tab, doc)
        })
    }

    /// Yields the texts of the tabs that show text once each in the order of their first tabs.
    pub(crate) fn docs(&self) -> impl Iterator<Item = &Doc> {
        self.docs_by_id().map(|(_, doc)| doc)
    }

    pub(crate) fn docs_mut(&mut self) -> impl Iterator<Item = &mut Doc> {
        self.tabs_docs_mut().filter_map(|(_, doc)| doc)
    }

    /// Yields the texts of the tabs that show text with their ids, in the order of their first tabs.
    pub(crate) fn docs_by_id(&self) -> impl Iterator<Item = (DocId, &Doc)> {
        let mut seen = Vec::new();
        let ids = self.iter().filter_map(Tab::doc_id);
        let ids = ids.filter(move |id| !seen.contains(id) && (seen.push(*id), true).1);
        ids.filter_map(|id| Some((id, self.documents.get(id)?)))
    }

    /// Yields the texts of the tabs that show text with their ids.
    pub(crate) fn docs_by_id_mut(&mut self) -> impl Iterator<Item = (DocId, &mut Doc)> {
        self.tabs_docs_mut().filter_map(|(tab, doc)| Some((tab.doc_id()?, doc?)))
    }

    /// Yields the texts of the tabs that show text with their ids and the state of their first views.
    pub(crate) fn texts_by_id_mut(&mut self) -> impl Iterator<Item = (DocId, Text<'_>)> {
        let texts = self.tabs_docs_mut();
        texts.filter_map(|(tab, doc)| Some((tab.doc_id()?, Text::new(doc?, &mut tab.views.text))))
    }

    /// Whether `tab` is not a Preview tab and has unsaved changes.
    pub(crate) fn tab_dirty(&self, tab: &Tab) -> bool {
        if tab.preview_tab {
            return false;
        }
        match &tab.content {
            TabContent::Text(_) => self.doc_of(tab).is_some_and(Doc::dirty),
            TabContent::View(view) => view.changes().is_some_and(|c| c.unsaved),
            _ => false,
        }
    }

    /// Whether the tab of `view` is open and has unsaved changes.
    pub(crate) fn dirty(&self, view: ViewId) -> bool {
        self.tab_by_id(view).is_some_and(|tab| self.tab_dirty(tab))
    }

    /// Whether any tab has unsaved changes.
    pub(crate) fn any_dirty(&self) -> bool {
        self.iter().any(|tab| self.tab_dirty(tab))
    }

    /// The tab that the focused pane shows.
    pub(crate) fn active_tab(&self) -> Option<&Tab> {
        self.focused_pane().active_tab()
    }

    /// Whether a pane shows the tab of `view`.
    pub(crate) fn shows(&self, view: ViewId) -> bool {
        self.panes.iter().any(|pane| pane.active == Some(view))
    }

    /// Identifies the view that the focused pane's tab shows.
    pub(crate) fn active(&self) -> Option<ViewId> {
        self.active_tab().map(Tab::id)
    }

    /// Makes every tab stay when the next file opens.
    pub(crate) fn pin_all(&mut self) {
        self.iter_mut().for_each(|t| t.transient = false);
    }

    /// Counts the changes to the documents and the tabs.
    ///
    /// A feature compares the count with the one that it last reconciled its state at.
    pub(crate) fn revision(&self) -> Revision {
        self.documents.revision() + self.changes
    }

    /// Keeps `doc` in the store for a new tab to show.
    pub(crate) fn add_doc(&mut self, doc: Doc) -> TabContent {
        TabContent::Text(self.documents.add(doc))
    }

    /// Moves the tabs of `old` to `path`.
    pub(crate) fn repath(&mut self, old: &str, path: &FilePath) {
        let Tabs { panes, documents, changes, .. } = self;
        for tab in panes.list.iter_mut().flat_map(|pane| &mut pane.tabs).filter(|t| t.path == old) {
            tab.path = path.clone();
            if let Some(id) = tab.doc_id() {
                documents.repath(id, old, path);
            }
            changes.bump();
        }
    }

    /// Puts `tab` after the tabs of the focused pane.
    pub(crate) fn push(&mut self, tab: Tab) {
        self.focused_pane_mut().tabs.push(tab);
        self.changes.bump();
    }

    /// Moves the tab of the focused pane at `from` to `to`.
    pub(crate) fn shift(&mut self, from: usize, to: usize) {
        let tabs = &mut self.focused_pane_mut().tabs;
        let tab = tabs.remove(from);
        tabs.insert(to, tab);
    }

    /// Puts `tab` at `at` among the tabs of the focused pane.
    pub(crate) fn insert(&mut self, at: usize, tab: Tab) {
        self.focused_pane_mut().tabs.insert(at, tab);
        self.changes.bump();
    }

    /// Puts `tab` in place of the tab of `view`, and adds the tab replaced to `closed`.
    pub(crate) fn replace(&mut self, view: ViewId, tab: Tab) {
        let Some(old) = self.tab_mut(view) else { return };
        let old = std::mem::replace(old, tab);
        self.release(old);
    }

    /// Adds `tab`, taken away, to `closed`.
    fn release(&mut self, tab: Tab) {
        let id = tab.doc_id().filter(|&id| !self.iter().any(|t| t.doc_id() == Some(id)));
        let doc = id.and_then(|id| self.documents.remove(id));
        self.closed.push(ClosedTab { tab, doc });
        self.changes.bump();
    }

    /// Puts `tab` in place of the tab of the same path, or else after the tabs of the focused pane.
    pub(crate) fn put(&mut self, tab: Tab) {
        match self.tab(&tab.path).map(Tab::id) {
            Some(view) => self.replace(view, tab),
            None => self.push(tab),
        }
    }

    /// Puts `tab` after the tab shown in the focused pane, or else after the pane's tabs.
    pub(crate) fn add(&mut self, tab: Tab) {
        let pane = self.focused_pane();
        let shown = pane.active.and_then(|view| pane.tabs.iter().position(|t| t.id() == view));
        match shown {
            Some(at) => self.insert(at + 1, tab),
            None => self.push(tab),
        }
    }

    /// Puts `tab` after the tab shown in the focused pane, and closes its transient tab if saved.
    ///
    /// A transient `tab` takes the place of the transient tab that it closes.
    pub(crate) fn place(&mut self, tab: Tab) {
        let tabs = &self.focused_pane().tabs;
        let replaced = tabs.iter().find(|t| t.transient && !self.tab_dirty(t)).map(Tab::id);
        let transient = tab.transient;
        self.pin_all();
        match replaced {
            Some(view) if transient => self.replace(view, tab),
            Some(view) => {
                let pane = self.focused_pane_mut();
                let tabs = &pane.tabs;
                let at = |id: Option<ViewId>| tabs.iter().position(|t| Some(t.id()) == id);
                let (old, shown) = (at(Some(view)).unwrap_or_default(), at(pane.active));
                let to = shown.map_or(tabs.len().saturating_sub(1), |shown| {
                    shown + 1 - usize::from(shown >= old)
                });
                let old = pane.tabs.remove(old);
                self.release(old);
                self.insert(to, tab);
            }
            None => self.add(tab),
        }
    }

    /// Removes the tab of `view` and shows the next tab or else the last.
    ///
    /// A pane left without tabs closes, unless it is the window's only pane.
    pub(crate) fn close(&mut self, view: ViewId) {
        let mut panes = self.panes.list.iter_mut();
        let found =
            panes.find_map(|pane| Some((pane.tabs.iter().position(|t| t.id() == view)?, pane)));
        let Some((at, pane)) = found else { return };
        let tab = pane.tabs.remove(at);
        if pane.active == Some(tab.id()) {
            let next = at.min(pane.tabs.len().saturating_sub(1));
            pane.active = pane.tabs.get(next).map(Tab::id);
        }
        self.release(tab);
        self.close_empty();
    }

    pub(crate) fn focused(&self) -> usize {
        self.focused
    }

    /// Ignores an `at` past the window's panes.
    pub(crate) fn focus(&mut self, at: usize) {
        if at < self.panes.len() {
            (self.focused, self.keys_pane) = (at, Some(at));
        }
    }

    /// Makes the pane at `at` the focused one while it draws.
    ///
    /// Unlike [`Tabs::focus`], the keys go back to the pane that had them once the panes are drawn.
    pub(crate) fn draw_as(&mut self, at: usize) {
        self.focused = at.min(self.panes.len() - 1);
    }

    /// Takes the pane that a command gave the keys to since the last take.
    pub(crate) fn take_keys_pane(&mut self) -> Option<usize> {
        self.keys_pane.take()
    }

    pub(crate) fn pane_of(&self, view: ViewId) -> Option<usize> {
        self.panes.iter().position(|pane| pane.tabs.iter().any(|t| t.id() == view))
    }

    /// Opens a second pane if needed and returns the index of the pane that is not `at`.
    pub(crate) fn other_pane(&mut self, at: usize) -> usize {
        if self.panes.len() == 1 {
            self.panes.list.insert(1, Pane::default());
            // The popped-out panes move one place along, and so does the one being drawn.
            if self.focused >= 1 {
                self.focused += 1;
            }
        }
        1 - at.min(1)
    }

    /// Puts `tab` after the tabs of the pane at `at`, and shows it there.
    pub(crate) fn push_to(&mut self, at: usize, tab: Tab) {
        let pane = &mut self.panes.list[at];
        pane.active = Some(tab.id());
        pane.tabs.push(tab);
        self.changes.bump();
    }

    /// Shows the focused pane's next tab, or its previous tab unless `forward`.
    ///
    /// It wraps at the ends.
    pub(crate) fn step(&mut self, forward: bool) {
        let pane = self.focused_pane_mut();
        let Some(at) = pane.active_index() else { return };
        let count = pane.tabs.len();
        let next = if forward { at + 1 } else { at + count - 1 } % count;
        pane.active = Some(pane.tabs[next].id());
    }

    /// Shows the tab of `view` in its pane.
    pub(crate) fn show_view(&mut self, view: ViewId) {
        if let Some(at) = self.pane_of(view) {
            self.panes.list[at].active = Some(view);
        }
    }

    /// Moves the tab of `view` to the end of the other pane.
    pub(crate) fn move_across(&mut self, view: ViewId) {
        let Some(from) = self.pane_of(view) else { return };
        let to = self.other_pane(from);
        self.move_into(view, to, usize::MAX);
    }

    /// Moves the tab of `view` to the place `at` in the pane `to`.
    ///
    /// The pane `to` then shows the tab and has the keys, and the pane that the tab left closes once empty.
    pub(crate) fn move_into(&mut self, view: ViewId, to: usize, at: usize) {
        let Some(from) = self.pane_of(view).filter(|&from| from != to && to < self.panes.len())
        else {
            return;
        };
        let pane = &mut self.panes.list[from];
        let Some(place) = pane.tabs.iter().position(|t| t.id() == view) else { return };
        let tab = pane.tabs.remove(place);
        if pane.active == Some(view) {
            pane.active = pane.tabs.get(place.min(pane.tabs.len().saturating_sub(1))).map(Tab::id);
        }
        let pane = &mut self.panes.list[to];
        pane.tabs.insert(at.min(pane.tabs.len()), tab);
        pane.active = Some(view);
        self.focus(to);
        self.close_empty();
    }

    /// Closes each pane without tabs while the window has another, and keeps the keys with a pane that is left.
    fn close_empty(&mut self) {
        while self.panes.len() > 1 {
            let Some(empty) = self.panes.iter().position(|pane| pane.tabs.is_empty()) else {
                break;
            };
            self.panes.list.remove(empty);
            if self.focused > empty || self.focused == self.panes.len() {
                self.focused = self.focused.saturating_sub(1);
                self.keys_pane = self.keys_pane.map(|pane| pane.min(self.panes.len() - 1));
            }
        }
    }

    /// Points every Preview tab at the file that the other pane shows, and a popped-out tab at that of
    /// [`Tabs::led_pane`].
    ///
    /// A Preview tab keeps its file while the other pane shows a file without such a view. It returns whether any
    /// Preview tab changed its file.
    pub(crate) fn follow(&mut self) -> bool {
        let mut changed = false;
        for at in 0..self.panes.len().min(2) {
            if self.panes.len() > 1 {
                changed |= self.follow_in(at, 1 - at);
            }
        }
        if let Some(led) = self.led_pane() {
            for at in self.panes.docked()..self.panes.list.len() {
                changed |= self.follow_in(at, led);
            }
        }
        changed
    }

    /// Points each Preview tab of the pane `at` at the file that the pane `led` shows.
    fn follow_in(&mut self, at: usize, led: usize) -> bool {
        let mut changed = false;
        let Some(target) = self.panes.list.get(led).and_then(Pane::active_tab) else {
            return false;
        };
        // A Structure tab follows a file's bytes that have fields.
        if let Some(link) = target.link().filter(|_| !target.preview_tab) {
            let path = target.path.clone();
            let stale: Vec<ViewId> = (self.panes.list[at].tabs.iter())
                .filter(|t| t.preview_tab && t.lists_fields() && !t.linked_to(&link))
                .map(Tab::id)
                .collect();
            for view in stale {
                let tab = Tab::new_fields(path.clone(), link.clone());
                let new = tab.id();
                self.replace(view, tab);
                let pane = &mut self.panes.list[at];
                pane.active = pane.active.map(|active| if active == view { new } else { active });
                changed = true;
            }
            return changed;
        }
        let Some(id) = target.doc_id().filter(|_| !target.preview_tab) else { return false };
        let Some(doc) = self.documents.get(id) else { return false };
        // A Variables tab follows a notebook, and any other Preview tab a text with a rendered view.
        let rendered = crate::views::preview::rendered(doc);
        let names = (variables::PREVIEW.offers)(doc).then_some(&variables::PREVIEW);
        let path = target.path.clone();
        let stale: Vec<(ViewId, &'static crate::views::Preview)> = (self.panes.list[at]
            .tabs
            .iter())
        .filter(|t| t.preview_tab && t.path != path)
        .filter_map(|t| Some((t.id(), if variables::is(t.preview) { names? } else { rendered? })))
        .collect();
        for (view, preview) in stale {
            let tab = Tab::new_preview(path.clone(), preview, id);
            let new = tab.id();
            self.replace(view, tab);
            let pane = &mut self.panes.list[at];
            pane.active = pane.active.map(|active| if active == view { new } else { active });
            changed = true;
        }
        changed
    }

    /// Picks the pane of the window whose tab the popped-out tabs follow.
    ///
    /// The pane with the keys leads, unless that pane shows a linked tab and the other pane leads.
    pub(crate) fn led_pane(&self) -> Option<usize> {
        let docked = self.panes.len();
        let keys = self.focused.min(docked - 1);
        let leads = |&at: &usize| self.panes[at].active_tab().is_some_and(|t| !t.is_linked());
        [keys, 1 - keys.min(1)].into_iter().filter(|&at| at < docked).find(leads)
    }

    /// Whether the Preview tab of `view` renders a file other than the one that it follows.
    pub(crate) fn stale(&self, view: ViewId) -> bool {
        let Some(tab) = self.tab_by_id(view).filter(|t| t.preview_tab) else { return false };
        let led = match (self.pane_of(view), self.popout_of(view)) {
            (Some(at), _) => (self.panes.len() > 1).then(|| 1 - at.min(1)),
            (None, Some(_)) => self.led_pane(),
            (None, None) => return false,
        };
        let led_tab = led.and_then(|at| self.panes[at].active_tab());
        // A table that opened from a Variables tab covers the notebook, whose names the tab still lists.
        let table = |led: &Tab| variables::is(tab.preview) && table::owns(&led.path);
        led_tab.is_none_or(|led_tab| led_tab.path != tab.path && !table(led_tab))
    }

    /// Searches the popped-out panes for the tab of `view`, and gives the pane's index among every pane.
    pub(crate) fn popout_of(&self, view: ViewId) -> Option<usize> {
        let docked = self.panes.docked();
        let mut popouts = self.panes.list.iter().enumerate().skip(docked);
        popouts.find(|(_, pane)| pane.tabs.iter().any(|t| t.id() == view)).map(|(at, _)| at)
    }

    /// Lists the popped-out tabs with their windows.
    pub(crate) fn popped_out(&self) -> Vec<(&Tab, Popout)> {
        let panes = self.panes.list.iter();
        let popped = panes.filter_map(|pane| Some((pane.active_tab()?, pane.popout?)));
        popped.collect()
    }

    /// Brings the window of the popped-out tab of `view` to the front on the next frame.
    pub(crate) fn raise(&mut self, view: ViewId) {
        let popout = self.popout_of(view).and_then(|at| self.panes.list[at].popout);
        if let Some(popout) = popout {
            self.raising = Some(popout.viewport);
        }
    }

    /// Lists the windows of the popped-out panes by their index among every pane.
    pub(crate) fn popouts(&self) -> Vec<(usize, Popout)> {
        let panes = self.panes.list.iter().enumerate();
        panes.filter_map(|(at, pane)| Some((at, pane.popout?))).collect()
    }

    /// Whether the pane being drawn is a popped-out one.
    pub(crate) fn popped(&self) -> bool {
        self.focused >= self.panes.len()
    }

    /// Makes the popped-out pane at `at` among every pane the focused one while it draws.
    ///
    /// [`Tabs::draw_as`] gives the focus back to a pane of the window.
    pub(crate) fn draw_popout(&mut self, at: usize) {
        if at >= self.panes.len() && at < self.panes.list.len() {
            self.focused = at;
        }
    }

    /// Moves the tab of `view` out of its pane and into a window of its own.
    ///
    /// It returns whether the tab moved. The pane that the tab left closes once empty.
    pub(crate) fn pop_out(&mut self, view: ViewId, popout: Popout) -> bool {
        let Some(from) = self.pane_of(view) else { return false };
        let pane = &mut self.panes.list[from];
        let Some(place) = pane.tabs.iter().position(|t| t.id() == view && t.pops_out()) else {
            return false;
        };
        let tab = pane.tabs.remove(place);
        if pane.active == Some(view) {
            pane.active = pane.tabs.get(place.min(pane.tabs.len().saturating_sub(1))).map(Tab::id);
        }
        let popped = Pane { tabs: vec![tab], active: Some(view), popout: Some(popout) };
        self.panes.list.push(popped);
        self.changes.bump();
        self.close_empty();
        true
    }

    /// Moves the popped-out tab of `view` back to the end of the pane `to`.
    ///
    /// A window of one pane splits for a linked tab, so that the tab follows the other pane as before. Any other tab
    /// docks in the pane with the keys where `to` is none. The keys stay where they are.
    pub(crate) fn dock(&mut self, view: ViewId, to: Option<usize>) {
        let Some(tab) = self.tab_by_id(view).filter(|_| self.popout_of(view).is_some()) else {
            return;
        };
        let linked = tab.is_linked();
        let keys = self.focused.min(self.panes.len() - 1);
        let to = match to.filter(|&to| to < self.panes.len() && self.panes.len() > 1) {
            Some(to) => to,
            None if linked => self.other_pane(keys),
            None => keys,
        };
        let Some(from) = self.popout_of(view) else { return };
        let tab = self.panes.list.remove(from).tabs.into_iter().find(|t| t.id() == view);
        let Some(tab) = tab else { return };
        let pane = &mut self.panes.list[to];
        pane.tabs.push(tab);
        pane.active = Some(view);
        self.changes.bump();
    }

    /// Closes each popped-out pane that has no tab left, and gives its window back.
    ///
    /// It runs between frames of the popped-out panes, which may close their own tabs while they draw.
    pub(crate) fn close_popouts(&mut self) -> Vec<egui::ViewportId> {
        let mut closed = Vec::new();
        self.panes.list.retain(|pane| match pane.popout {
            Some(popout) if pane.tabs.is_empty() => {
                closed.push(popout.viewport);
                false
            }
            _ => true,
        });
        self.focused = self.focused.min(self.panes.list.len() - 1);
        closed
    }

    /// Lets go of each tab that was closed, and keeps the history of a document that no tab shows any longer.
    pub(crate) fn forget(&mut self) {
        for ClosedTab { tab, doc } in std::mem::take(&mut self.closed) {
            // A tab replaced by another of its path leaves its history to that one.
            if crate::workspace::paths::on_disk(&tab.path)
                && !self.contains(&tab.path)
                && let Some(doc) = doc
                && let Some(closed) = doc.into_closed(tab.views.text.selection)
            {
                self.documents.closed.keep(&tab.path, closed);
            }
        }
    }

    /// Puts the tab that the focused pane shows first in `recent`.
    pub(crate) fn remember_active(&mut self) {
        let Some(active) = self.panes.list[self.focused].active else { return };
        if self.recent.first() != Some(&active) {
            self.recent.retain(|&view| view != active);
            self.recent.insert(0, active);
            self.recent.truncate(64);
        }
    }
}
