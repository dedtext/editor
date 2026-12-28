//! Dragging a tab to another window.
//!
//! A tab dragged past the window's edge becomes a native drag. On the drop, the window sends the tab to the window of
//! this process under the pointer, or else to a new window. The tab closes here once the other window accepts it.
//!
//! A text keeps the unsaved changes, the selection and the undo history. A terminal moves with its shell running, so its
//! tab closes at the drop and opens here again if the move fails. Other tabs move by path.

use std::path::Path;

use ropey::Rope;

use super::{Root, Tab, TabContent, Window};
use crate::document::Doc;
use crate::features::{browser, terminal};
use crate::focus::{self, ViewId};
use crate::system::desktop::{self, ScreenPoint, TabPictures, WindowOwner};
use crate::system::work::{self, Work};
use crate::views::preview;
use crate::window::WindowId;
use crate::window::directory::{self, Arrival, Handoff, Reply};
use crate::workspace::FilePath;
use crate::workspace::paths;

/// The tabs moving out of the window and into it.
#[derive(Default)]
pub(crate) struct Handoffs {
    /// The tab in a native drag.
    dragging: Option<ViewId>,
    /// The tabs sent to other windows that have not answered.
    outgoing: Vec<Outgoing>,
    /// The texts from other windows that are still being read.
    incoming: Vec<Incoming>,
    /// Where each pane was last drawn, to pick the pane under a drop.
    pub(crate) panes: Vec<egui::Rect>,
}

/// A tab sent to another window.
struct Outgoing {
    view: ViewId,
    /// The name of the tab in the messages.
    label: String,
    /// The tab's text at the drop.
    text: Option<Rope>,
    /// The text's version at the drop.
    version: Option<i32>,
    handoff: Handoff,
    /// Whether the tab goes to a new window.
    started: bool,
    /// Sends whether a window took the tab, false if no window listened.
    work: Option<Work<bool>>,
}

/// A text from another window.
struct Incoming {
    pane: usize,
    selection: (usize, usize),
    reply: Reply,
    work: Option<Work<Doc>>,
}

impl Window {
    /// Whether the tab of `view` can move to another window.
    pub(crate) fn leaves(&self, view: ViewId) -> bool {
        // The file of a run of `ded --wait` stays in its window, which the run waits on.
        !self.waiting
            && self.tabs.tab_by_id(view).is_some_and(|tab| {
                let unsaved_view =
                    matches!(tab.content, TabContent::View(_)) && self.tabs.tab_dirty(tab);
                let moves = browser::owns(&tab.path) || terminal::owns(&tab.path);
                let page = matches!(tab.content, TabContent::Page) && !moves;
                !tab.preview_tab && !page && !unsaved_view
            })
    }
}

/// Finds the window that takes a tab dropped over the window of `owner`.
///
/// A window of another app or of another editor does not take tabs, so the tab then goes to a new window.
fn taker(owner: Option<WindowOwner>) -> Option<WindowId> {
    let own_process = owner.filter(|o| o.pid == std::process::id());
    own_process.and_then(|o| directory::numbered(o.window))
}

impl Root {
    /// Turns a tab drag into a native drag once the pointer reaches the window's edge.
    pub(crate) fn drag_tab_out(&mut self, ctx: &egui::Context) {
        let Some((band, k)) = ui::band::dragged_tab(ctx) else { return };
        if !desktop::leaving(ctx) {
            return;
        }
        let pane = self.bands.iter().position(|b| *b == Some(band));
        let tab = pane.and_then(|pane| self.window.tabs.panes().get(pane)?.tabs.get(k));
        let Some((view, path)) = tab.map(|tab| (tab.id(), tab.path.clone())) else { return };
        let pops_out = self.window.pops_out(view);
        if !pops_out && !self.window.leaves(view) {
            return;
        }
        let this_window = desktop::window_number(ctx);
        // The page of a tab that is not shown is not in the picture of the window.
        let shown = pane.filter(|&pane| self.window.tabs.panes()[pane].active_index() == Some(k));
        let area = shown.and_then(|pane| self.handoffs.panes.get(pane).copied());
        let pictures = TabPictures {
            tab: ui::drag::ghost_picture(ctx),
            window: ui::drag::window_picture(ctx, area),
            opens_window: Box::new(move |owner| match owner {
                Some(owner) if owner.is_own(this_window) => false,
                _ => pops_out || taker(owner).is_none(),
            }),
        };
        if desktop::drag_tab_out(ctx, Path::new(&path), pictures) {
            egui::DragAndDrop::clear_payload(ctx);
            ctx.stop_dragging();
            self.handoffs.dragging = Some(view);
        }
    }

    /// Sends the dropped tab to the window under the drop.
    pub(crate) fn send_dropped_tab(&mut self, ctx: &egui::Context) {
        let Some(at) = desktop::tab_dropped(ctx) else { return };
        let owner = desktop::window_owner(at);
        let this_window = desktop::window_number(ctx);
        let Some(view) = self.handoffs.dragging.take() else { return };
        if owner.is_some_and(|o| o.is_own(this_window)) {
            return;
        }
        // A linked tab follows this window's panes, so it pops out into a window of its own wherever it lands.
        if self.window.pops_out(view) {
            return self.pop_out_at(ctx, view, at);
        }
        self.send_tab(ctx, view, taker(owner), at);
    }

    /// Sends the tab of `view` to the window `target`, or to a new window.
    pub(crate) fn send_tab(
        &mut self,
        ctx: &egui::Context,
        view: ViewId,
        target: Option<WindowId>,
        at: ScreenPoint,
    ) {
        if self.handoffs.outgoing.iter().any(|o| o.view == view) {
            return;
        }
        let tabs = &self.window.tabs;
        let Some(tab) = tabs.tab_by_id(view) else { return };
        let doc = tabs.doc_of(tab);
        let (text, version) = (doc.map(|doc| doc.text().clone()), doc.map(Doc::version));
        // A web page moves by its address.
        let address = self.extensions.browser.url(&tab.path).map(FilePath::from);
        let (path, selection) = (address.unwrap_or(tab.path.clone()), tab.views.text.selection);
        let history = doc.map(Doc::moved_history);
        let terminals = &mut self.extensions.terminals;
        let label = match terminal::owns(&path) {
            true => terminals.title(&path),
            false => self.window.label(&path),
        };
        let terminal = terminals.send(&path);
        if terminal.is_some() {
            self.window.tabs.close(view);
            self.window.tabs.forget();
        }
        let handoff = Handoff { path, text: None, history, terminal, selection, at };
        let mut outgoing =
            Outgoing { view, label, text, version, handoff, started: false, work: None };
        match target {
            Some(target) => outgoing.work = Some(self.handoff(ctx, &outgoing, target)),
            None if self.send_to_new_window(ctx, &mut outgoing) => {}
            None => return self.keep(&outgoing),
        }
        self.handoffs.outgoing.push(outgoing);
    }

    /// Closes the tabs that other windows took, and sends untaken tabs to a new window.
    pub(crate) fn poll_outgoing_tabs(&mut self, ctx: &egui::Context) {
        for mut outgoing in std::mem::take(&mut self.handoffs.outgoing) {
            let (taken, outcome) = work::poll(&mut outgoing.work);
            match (taken.first(), outcome) {
                (Some(true), _) if outgoing.handoff.terminal.is_some() => {}
                (Some(true), _) => self.close_moved(outgoing.view, outgoing.version),
                (Some(false), _) if !outgoing.started => {
                    if self.send_to_new_window(ctx, &mut outgoing) {
                        self.handoffs.outgoing.push(outgoing);
                    } else {
                        self.keep(&outgoing);
                    }
                }
                (Some(false), _) => {
                    self.could_not_move(&outgoing.label, "The new window did not start");
                    self.keep(&outgoing);
                }
                (None, Some(outcome)) => {
                    self.could_not_move(&outgoing.label, &outcome.why());
                    self.keep(&outgoing);
                }
                (None, None) => self.handoffs.outgoing.push(outgoing),
            }
        }
    }

    /// Opens the terminal of `outgoing` here again after a failed move.
    fn keep(&mut self, outgoing: &Outgoing) {
        if let Some(moving) = &outgoing.handoff.terminal {
            let pane = self.window.tabs.focused();
            self.extensions.terminals.receive(&mut self.window, pane, moving);
        }
    }

    /// Starts a new window for `outgoing`, and returns whether the window started.
    fn send_to_new_window(&mut self, ctx: &egui::Context, outgoing: &mut Outgoing) -> bool {
        match (self.window.shared.platform.new_window)(&[], &[]) {
            Ok(target) => {
                outgoing.work = Some(self.handoff(ctx, outgoing, target));
                outgoing.started = true;
                true
            }
            Err(why) => {
                self.could_not_move(&outgoing.label, &why);
                false
            }
        }
    }

    /// Sends `outgoing` to the window `target` off the frame. The work sends whether the window took the tab.
    fn handoff(&self, ctx: &egui::Context, outgoing: &Outgoing, target: WindowId) -> Work<bool> {
        let (handoff, text) = (outgoing.handoff.clone(), outgoing.text.clone());
        // The other window gives up reading the tab's file after the same time.
        let patience = self.window.shared.limits.background;
        Work::start(ctx, None, move |job| {
            let handoff = Handoff { text: text.as_ref().map(String::from), ..handoff };
            let (reply, answer) = Reply::new();
            if !directory::post(target, Arrival::Tab(handoff, reply)) {
                job.send(false);
                return Ok(());
            }
            match answer.recv_timeout(patience) {
                Ok(Ok(())) => job.send(true),
                Ok(Err(why)) => return Err(why),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    return Err("The other window did not answer".into());
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("The other window could not open it".into());
                }
            };
            Ok(())
        })
    }

    /// Closes the tab of `view` unless its text changed since `version`.
    fn close_moved(&mut self, view: ViewId, version: Option<i32>) {
        let window = &mut self.window;
        if window.tabs.doc_in(view).map(Doc::version) == version {
            // The tab lives on in the other window, so Reopen Closed Tab does not offer it.
            window.tabs.close(view);
            return window.tabs.forget();
        }
        let label = window.tabs.tab_by_id(view).map(|tab| window.label(&tab.path));
        let label = label.unwrap_or_default();
        let why = format!("`{label}` changed during the move and stays open here too");
        window.shared.toasts.push(Err(why));
    }

    fn could_not_move(&mut self, label: &str, why: &str) {
        self.window.shared.toasts.push(Err(format!("Could not move `{label}`\n{why}")));
    }

    /// Opens a tab from another window under the drop and answers `reply`.
    ///
    /// If the file is already open here, the tab is refused unless the texts match.
    pub(crate) fn receive_tab(&mut self, ctx: &egui::Context, handoff: Handoff, reply: Reply) {
        if self.window.waiting {
            return reply.refuse("This window shows the file of `ded --wait` alone");
        }
        let at = desktop::from_screen(ctx, handoff.at);
        let panes = &self.handoffs.panes;
        let pane = at.and_then(|at| panes.iter().position(|pane| pane.contains(at)));
        let pane = pane.unwrap_or(self.window.tabs.focused());
        self.window.tabs.focus(pane);
        let Handoff { path, text, history, terminal, selection, .. } = handoff;
        if let Some(moving) = terminal {
            return match self.extensions.terminals.receive(&mut self.window, pane, &moving) {
                true => reply.accept(),
                false => reply.refuse("The terminal is no longer moving"),
            };
        }
        if browser::is_address(&path) {
            self.extensions.browser.open(ctx, &mut self.window, pane, &path);
            return reply.accept();
        }
        let tabs = &self.window.tabs;
        let open = tabs.tab(&path).filter(|_| paths::untitled(&path).is_none());
        // A file that is still loading counts as different.
        let same = |text: &str| {
            open.and_then(|tab| tabs.doc_of(tab)).is_some_and(|doc| doc.text() == text)
        };
        match (text, open) {
            (Some(text), Some(_)) if !same(&text) => {
                reply.refuse("The other window has the file open with other changes")
            }
            (Some(text), None) => {
                let background = Some(self.window.shared.limits.background);
                let work = Work::start(ctx, background, move |job| {
                    let mut doc = Doc::with_text(Path::new(""), &path, &text)?;
                    history.into_iter().for_each(|history| doc.adopt_moved(history));
                    job.send(doc);
                    Ok(())
                });
                self.handoffs.incoming.push(Incoming { pane, selection, reply, work: Some(work) });
            }
            _ => {
                self.open(ctx, &path, true);
                reply.accept();
            }
        }
    }

    /// Opens each incoming text once read, and answers its window.
    pub(crate) fn poll_incoming_tabs(&mut self, ctx: &egui::Context) {
        for mut incoming in std::mem::take(&mut self.handoffs.incoming) {
            let (docs, outcome) = work::poll(&mut incoming.work);
            match (docs.into_iter().next(), outcome) {
                (Some(doc), _) => {
                    self.place(ctx, incoming.pane, incoming.selection, doc);
                    incoming.reply.accept();
                }
                (None, Some(outcome)) => incoming.reply.refuse(&outcome.why()),
                (None, None) => self.handoffs.incoming.push(incoming),
            }
        }
    }

    /// Opens `doc` in a new focused tab at the end of `pane`.
    fn place(&mut self, ctx: &egui::Context, pane: usize, selection: (usize, usize), mut doc: Doc) {
        let window = &mut self.window;
        if paths::untitled(doc.path()).is_some() && window.tabs.contains(doc.path()) {
            doc.rename(&window.next_untitled());
        }
        let path = doc.path().clone();
        let opening = preview::opening(doc.kind(), &path);
        let tab = Tab::new(path.clone(), opening, window.tabs.add_doc(doc));
        let view = tab.id();
        let pane = pane.min(window.tabs.panes().len() - 1);
        window.tabs.push_to(pane, tab);
        window.tabs.focus(pane);
        if let Some(mut text) = window.tabs.text_mut(view) {
            text.set_selection(selection);
        }
        ctx.memory_mut(|m| m.request_focus(focus::code_text(view)));
        self.extensions.tree.peek_at(&path, &window.folders);
    }
}
