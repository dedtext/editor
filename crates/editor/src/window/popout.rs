//! Tabs that show in windows of their own.
//!
//! A linked tab is a Preview, Variables or Structure tab. The tab of Find in Workspace and the table of a notebook's
//! name pop out as a linked tab does, but they follow no pane. A drag out of the window or its menu pops the tab out into a
//! window of its own. The tab stays in the state of the window that the tab left and follows that window's panes. That
//! window draws the tab in a child viewport. A drag of the tab back over the window docks the tab in the pane under the
//! drop, and a drop anywhere else moves the popped-out window there. Closing the popped-out window closes the tab.
//!
//! A restart and Reopen Closed Window pop each linked tab out again, at the same place, once the window's files load.

use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;
use std::sync::Mutex;

use egui::{Ui, ViewportClass, ViewportCommand, ViewportId};

use super::tabs::Popout;
use super::{Command, Root, Tab, TabContent, Window, WindowId};
use crate::document::{DocId, Position};
use crate::features::git::page::DIFF;
use crate::features::notebook::{table, variables};
use crate::features::search::workspace::SEARCH;
use crate::focus::ViewId;
use crate::system::desktop::{self, ScreenPoint, TabPictures};
use crate::system::state::{LinkedView, PoppedTab};
use crate::system::work;
use crate::workspace::FilePath;

/// The smallest size of a popped-out window, in points.
const SMALLEST: egui::Vec2 = egui::vec2(360.0, 280.0);

/// The step from the pane that a tab leaves to the window that it pops out into.
const STEP: egui::Vec2 = egui::vec2(28.0, 28.0);

/// The popped-out tabs of the windows that have not drawn their first frame since a restart or a reopen.
static ARRIVING: Mutex<Vec<(WindowId, Vec<PoppedTab>)>> = Mutex::new(Vec::new());

/// Pops `popouts` out again in the window `id` once the window's files load.
pub(crate) fn arrive(id: WindowId, popouts: Vec<PoppedTab>) {
    if !popouts.is_empty() {
        work::lock(&ARRIVING).push((id, popouts));
    }
}

/// The state of the popped-out windows between frames.
#[derive(Default)]
pub(crate) struct Popouts {
    /// The title that each window was last given.
    titles: HashMap<ViewportId, String>,
    /// The tab band that the popped-out pane drew last.
    pub(crate) band: Option<egui::Id>,
    /// The popped-out tab in a native drag.
    dragging: Option<ViewId>,
    /// The requests that wait until every popped-out window has drawn.
    requests: Vec<Request>,
    /// The tabs to pop out again once the window's files load.
    arriving: Vec<PoppedTab>,
}

/// A request from a popped-out window to the window that draws it.
enum Request {
    Close(ViewId),
    Dock(ViewId, Option<ScreenPoint>),
    /// Shows these chars of a file in the window that the tab left.
    Reveal(FilePath, Range<Position>),
    /// Opens the table of this name in a notebook's kernel from the popped-out Variables tab of the view.
    OpenTable(ViewId, DocId, String),
}

impl Popouts {
    /// Queues the opening of the table `name` until the popped-out windows have drawn.
    pub(crate) fn open_table(&mut self, variables: ViewId, doc: DocId, name: String) {
        self.requests.push(Request::OpenTable(variables, doc, name));
    }
}

impl Tab {
    /// Whether the tab can show in a separate window that its first window still draws.
    pub(crate) fn pops_out(&self) -> bool {
        self.is_linked() || self.path == SEARCH || table::owns(&self.path)
    }

    /// Whether the tab shows the file of the other pane.
    pub(crate) fn is_linked(&self) -> bool {
        self.preview_tab || self.path == DIFF
    }

    /// Classifies a linked tab as a Preview, a Variables or a Structure tab.
    pub(crate) fn linked_view(&self) -> Option<LinkedView> {
        match self.preview_tab {
            false => None,
            true if self.lists_fields() => Some(LinkedView::Structure),
            true if variables::is(self.preview) => Some(LinkedView::Variables),
            true => Some(LinkedView::Preview),
        }
    }
}

impl Window {
    /// Lists the popped-out tabs with the place and the size of their windows.
    pub(crate) fn popped_tabs(&self) -> Vec<PoppedTab> {
        let tabs = self.tabs.popped_out().into_iter();
        let popped = tabs.filter_map(|(tab, popout)| {
            let rects = |i: &egui::InputState| (i.viewport().outer_rect, i.viewport().inner_rect);
            let (outer, inner) = self.ctx.input_for(popout.viewport, rects);
            let at = outer.map(|outer| outer.min).or(popout.at);
            let size = inner.map_or(popout.size, |inner| inner.size());
            let (at, size) = (at.map(|at| whole(at.to_vec2())), Some(whole(size)));
            Some(PoppedTab { view: tab.linked_view()?, at, size })
        });
        popped.collect()
    }

    /// Whether the tab of `view` is in a pane of the window and can pop out of it.
    pub(crate) fn pops_out(&self, view: ViewId) -> bool {
        let pops = self.tabs.tab_by_id(view).is_some_and(Tab::pops_out);
        pops && self.tabs.pane_of(view).is_some()
    }

    /// Whether the tab of `view` shows in a window of its own.
    pub(crate) fn docks(&self, view: ViewId) -> bool {
        self.tabs.popout_of(view).is_some()
    }
}

impl Root {
    /// Pops the tab of `view` out into a window whose corner is at `at` on the screen, or else over its pane.
    ///
    /// The window takes the size of the pane where `size` is none.
    pub(crate) fn pop_out(
        &mut self,
        ctx: &egui::Context,
        view: ViewId,
        at: Option<egui::Pos2>,
        size: Option<egui::Vec2>,
    ) {
        let Some(pane) = self.window.tabs.pane_of(view) else { return };
        let area = self.handoffs.panes.get(pane).copied();
        let inner = ctx.input(|i| i.viewport().inner_rect);
        let size = size.or(area.map(|area| area.size())).unwrap_or(SMALLEST * 1.5).max(SMALLEST);
        let over = inner.zip(area).map(|(inner, area)| inner.min + area.min.to_vec2() + STEP);
        let viewport = ViewportId::from_hash_of(("popout", self.window.id, view));
        let popout = Popout { viewport, at: at.or(over), size };
        self.window.tabs.pop_out(view, popout);
    }

    /// Pops out the tab of `view` that a native drag dropped at `at` outside the window.
    ///
    /// The new window opens with the tab under the pointer, past the window's buttons.
    pub(crate) fn pop_out_at(&mut self, ctx: &egui::Context, view: ViewId, at: ScreenPoint) {
        self.pop_out(ctx, view, corner_at(ctx, at), None);
    }

    /// Pops out again each tab that a restart or a reopen carried after the files of the window load.
    ///
    /// A tab whose view the file that it would follow does not offer stays closed.
    fn restore_popouts(&mut self, ctx: &egui::Context) {
        let arriving = {
            let mut arriving = work::lock(&ARRIVING);
            let at = arriving.iter().position(|(id, _)| *id == self.window.id);
            at.map(|at| arriving.remove(at).1)
        };
        self.popouts.arriving.extend(arriving.into_iter().flatten());
        let tabs = &self.window.tabs;
        let loading = tabs.iter().any(|tab| matches!(tab.content, TabContent::Loading(..)));
        if loading || tabs.led_pane().is_none() {
            return;
        }
        for popped in std::mem::take(&mut self.popouts.arriving) {
            // A pane that the last tab left empty has closed, which moves the other pane.
            let Some(led) = self.window.tabs.led_pane() else { break };
            let Some(source) = self.window.tabs.panes()[led].active_tab().map(Tab::id) else {
                break;
            };
            match popped.view {
                LinkedView::Preview => self.window.open_preview(source),
                LinkedView::Variables => self.window.open_variables(source),
                LinkedView::Structure => self.window.open_fields(source),
            }
            let tabs = &self.window.tabs;
            let opened = (tabs.panes().get(1 - led.min(1)))
                .and_then(|pane| pane.active_tab())
                .filter(|tab| tab.linked_view() == Some(popped.view))
                .map(Tab::id);
            let (at, size) = (popped.at.map(|at| points(at).to_pos2()), popped.size.map(points));
            if let Some(view) = opened {
                self.pop_out(ctx, view, at, size);
            }
        }
    }

    /// Docks the popped-out tab of `view` in the pane under the screen point `at`, or else in the pane without the keys.
    pub(crate) fn dock(&mut self, ctx: &egui::Context, view: ViewId, at: Option<ScreenPoint>) {
        // A popped-out pane docks only once it is no longer being drawn.
        if self.window.tabs.popped() {
            return self.popouts.requests.push(Request::Dock(view, at));
        }
        let local = at.and_then(|at| desktop::from_screen(ctx, at));
        let panes = &self.handoffs.panes;
        let pane = local.and_then(|local| panes.iter().position(|pane| pane.contains(local)));
        self.window.tabs.dock(view, pane);
    }

    /// Shows the `found` match of Find in Workspace.
    ///
    /// A match pressed in a popped-out window shows in the window that the tab left.
    pub(crate) fn reveal_found(&mut self, (path, range): (FilePath, Range<Position>)) {
        match self.window.tabs.popped() {
            true => self.popouts.requests.push(Request::Reveal(path, range)),
            false => self.reveal((path, range), true),
        }
    }

    /// Draws each popped-out tab in a window of its own, and carries out what those windows ask.
    pub(crate) fn draw_popouts(&mut self, ctx: &egui::Context) {
        self.restore_popouts(ctx);
        if let Some(viewport) = self.window.tabs.raising.take() {
            super::raise(ctx, viewport);
        }
        let parent_window = desktop::window_number(ctx);
        let keys = self.window.tabs.focused();
        for (at, popout) in self.window.tabs.popouts() {
            let mut builder = egui::ViewportBuilder::default()
                .with_title(desktop::title(popout.viewport))
                .with_inner_size(popout.size)
                .with_min_inner_size(SMALLEST)
                .with_fullsize_content_view(true)
                .with_titlebar_shown(false)
                .with_title_shown(false)
                .with_transparent(true);
            if let Some(at) = popout.at {
                builder = builder.with_position(at);
            }
            let request = ctx.show_viewport_immediate(popout.viewport, builder, |ui, class| {
                self.window.tabs.draw_popout(at);
                self.popout_frame(ui, class, parent_window)
            });
            self.window.tabs.draw_as(keys);
            self.popouts.requests.extend(request);
        }
        for request in std::mem::take(&mut self.popouts.requests) {
            match request {
                Request::Close(view) => self.ask_close_tab(view),
                Request::Dock(view, at) => self.dock(ctx, view, at),
                Request::Reveal(path, range) => {
                    self.reveal((path, range), true);
                    super::raise(ctx, ctx.viewport_id());
                }
                Request::OpenTable(variables, doc, name) => {
                    let Root { window, extensions, .. } = self;
                    extensions.notebook.open_table(window, variables, (doc, &name));
                    // A table that is popped out already comes forward in its own window.
                    if window.tabs.raising.is_none() {
                        super::raise(ctx, ctx.viewport_id());
                    }
                }
            }
        }
        for viewport in self.window.tabs.close_popouts() {
            self.popouts.titles.remove(&viewport);
            desktop::forget_native_window(viewport);
        }
    }

    /// Draws the band and the page of the popped-out pane being drawn.
    fn popout_frame(
        &mut self,
        ui: &mut Ui,
        class: ViewportClass,
        parent_window: Option<isize>,
    ) -> Option<Request> {
        let ctx = ui.ctx().clone();
        let view = self.window.tabs.active()?;
        let own_window = class == ViewportClass::Immediate;
        if own_window {
            ui::set_window_salt(&ctx, self.window.id.0);
            ui::set_window_radius(&ctx, desktop::corner_radius(&ctx).unwrap_or_default());
            self.retitle_popout(&ctx, view);
            #[cfg(target_os = "macos")]
            super::title_bar(ui);
        }
        let keys = own_window && ctx.input(|i| i.focused);
        let page = egui::Frame::central_panel(ui.style()).inner_margin(egui::Margin::ZERO);
        egui::CentralPanel::default().frame(page).show(ui, |ui| {
            self.tab_band(ui);
            // The band's close button leaves the pane empty until the window closes after this frame.
            if self.window.tabs.active().is_some() {
                self.tab_page(ui, keys);
            }
        });
        let close_keys = Command::CloseTab.keys();
        let closes = own_window && ctx.input(|i| i.viewport().close_requested());
        let pressed = keys && ctx.input_mut(|i| close_keys.iter().any(|k| i.consume_shortcut(k)));
        if closes || pressed {
            return Some(Request::Close(view));
        }
        self.drag_popout(&ctx, view, parent_window);
        desktop::update_overhang(&ctx);
        let dropped =
            desktop::tab_dropped(&ctx).filter(|_| self.popouts.dragging.take().is_some())?;
        // A drop over the window that the tab left docks the tab, and a drop anywhere else but on its own window moves
        // its window there.
        let owner = desktop::window_owner(dropped).map(|owner| owner.window);
        if owner.is_some() && owner == parent_window {
            return Some(Request::Dock(view, Some(dropped)));
        }
        if owner.is_none() || owner != desktop::window_number(&ctx) {
            let corner = corner_at(&ctx, dropped);
            corner
                .into_iter()
                .for_each(|at| ctx.send_viewport_cmd(ViewportCommand::OuterPosition(at)));
        }
        None
    }

    /// Turns a drag of the popped-out tab into a native drag once the pointer reaches the edge of the window.
    ///
    /// A drop over the window `docks` docks the tab.
    fn drag_popout(&mut self, ctx: &egui::Context, view: ViewId, docks: Option<isize>) {
        let Some((band, _)) = ui::band::dragged_tab(ctx) else { return };
        if self.popouts.band != Some(band) || !desktop::leaving(ctx) {
            return;
        }
        let Some(path) = self.window.tabs.path(view).cloned() else { return };
        let stays = desktop::window_number(ctx);
        let pictures = TabPictures {
            tab: ui::drag::ghost_picture(ctx),
            window: ui::drag::window_picture(ctx, Some(ctx.content_rect())),
            opens_window: Box::new(move |owner| {
                owner.is_none_or(|o| ![docks, stays].contains(&Some(o.window)))
            }),
        };
        if desktop::drag_tab_out(ctx, Path::new(&path), pictures) {
            egui::DragAndDrop::clear_payload(ctx);
            ctx.stop_dragging();
            self.popouts.dragging = Some(view);
        }
    }

    /// Names the popped-out window after the tab of `view`.
    ///
    /// On macOS the title changes only after the platform has found the window by its first title.
    fn retitle_popout(&mut self, ctx: &egui::Context, view: ViewId) {
        let found = !cfg!(target_os = "macos") || desktop::window_number(ctx).is_some();
        let Some(tab) = self.window.tabs.tab_by_id(view).filter(|_| found) else { return };
        let title = self.extensions.tab_title(&self.window, tab);
        let viewport = ctx.viewport_id();
        if self.popouts.titles.get(&viewport) != Some(&title) {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.popouts.titles.insert(viewport, title);
        }
    }
}

/// Rounds `points` to whole points.
pub(crate) fn whole(points: egui::Vec2) -> [i32; 2] {
    [points.x.round() as i32, points.y.round() as i32]
}

/// Turns a place or a size in whole points into points.
pub(crate) fn points([x, y]: [i32; 2]) -> egui::Vec2 {
    egui::vec2(x as f32, y as f32)
}

/// Places the corner of a window so that the first tab of the band is under the screen point `at`.
///
/// The point is read in the window of the viewport that draws now.
fn corner_at(ctx: &egui::Context, at: ScreenPoint) -> Option<egui::Pos2> {
    let inner = ctx.input(|i| i.viewport().inner_rect)?;
    let local = desktop::from_screen(ctx, at)?;
    let header = ui::Theme::from_visuals(&ctx.global_style().visuals).page_header();
    let grip = egui::vec2(ui::band::LIGHTS_WIDTH + 48.0, header / 2.0);
    Some(inner.min + local.to_vec2() - grip)
}

#[cfg(test)]
mod tests;
