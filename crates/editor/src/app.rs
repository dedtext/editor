//! The app and every window of the process.
//!
//! The ROOT viewport draws the first window. Each other window draws in a deferred viewport of its own, so that a
//! window repaints apart from the others.
//!
//! eframe quits when ROOT closes. So where the window in ROOT closes while another window stays open, that other window
//! moves into ROOT and keeps its state. Closing the last window quits.
//!
//! A window opens in the first frame of its own viewport, so that the work that it starts wakes that viewport.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use egui::{ViewportCommand, ViewportId};
use raw_window_handle::HasWindowHandle;
use serde::{Deserialize, Serialize};

use crate::system::instance::{Incoming, Listener, Sent};
use crate::system::work;
use crate::window::directory::{self, Arrival};
use crate::window::{Root, WindowId};

/// A window to open on paths, and on the terminals of a restart.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewWindow {
    /// The folder or file that the window is on, or none for a window of no folder.
    pub target: Option<PathBuf>,
    /// The other folders and files that open in the window.
    pub open: Vec<PathBuf>,
    /// The marks that `ded` trimmed from the end of the target.
    pub marks: String,
    /// Whether the window is for a run of `ded --wait` on the target.
    #[serde(default)]
    pub wait: bool,
    /// The terminals that a restart carries over.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub terminals: Vec<crate::system::state::ResumeTerminal>,
    /// The web pages that a restart carries over.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pages: Vec<crate::system::state::WebTab>,
    /// The popped-out linked tabs that a restart carries over.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub popouts: Vec<crate::system::state::PoppedTab>,
    /// Whether a restart carries the window over with all of its tabs.
    #[serde(default)]
    pub resumes: bool,
    /// The folder of the shell that ran `ded`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub here: Option<PathBuf>,
    /// The corner of the window on the screen that a restart carries over, in whole points.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<[i32; 2]>,
    /// The inner size of the window that a restart carries over, in whole points.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<[i32; 2]>,
}

impl NewWindow {
    /// Targets the first of `folders`, and opens the other folders and then `files` in the same window.
    pub fn new(folders: &[PathBuf], files: &[PathBuf]) -> NewWindow {
        let target = folders.first().cloned();
        let open = folders.iter().skip(1).chain(files).cloned().collect();
        NewWindow { target, open, marks: String::new(), ..NewWindow::default() }
    }

    /// Targets the first folder or else the first file of `paths` and opens the other paths in the same window.
    pub(crate) fn showing(mut paths: Vec<PathBuf>) -> NewWindow {
        let first = paths.iter().position(|path| path.is_dir()).unwrap_or(0);
        let target = (!paths.is_empty()).then(|| paths.remove(first));
        NewWindow { target, open: paths, ..NewWindow::default() }
    }
}

/// Starts the new build on the windows of a restart, and returns once the new build has opened.
pub type Relaunch = dyn Fn(&[NewWindow]) -> Result<(), String> + Send + Sync;

/// The windows that were requested since the app's last frame.
static PENDING_WINDOWS: Mutex<Vec<(WindowId, NewWindow)>> = Mutex::new(Vec::new());

/// The context of the app. A request for a window wakes ROOT through it.
static CONTEXT: OnceLock<egui::Context> = OnceLock::new();

/// Wakes ROOT to handle the requests to the app.
pub(crate) fn wake() {
    if let Some(ctx) = context() {
        ctx.request_repaint_of(ViewportId::ROOT);
    }
}

/// Reads the context once the app has started.
pub(crate) fn context() -> Option<&'static egui::Context> {
    CONTEXT.get()
}

/// The count of the frames that any window drew with the focus.
static FOCUSED_FRAMES: AtomicU64 = AtomicU64::new(0);

/// Whether a window asked to restart in the new build.
static RESTART: AtomicBool = AtomicBool::new(false);

/// Whether the person agreed that the restart stops the commands of the terminals.
static RESTART_CONFIRMED: AtomicBool = AtomicBool::new(false);

/// Requests a window on the first of `folders` with the other folders and then `files` in it.
///
/// The window opens on the app's next frame. Requests to the id returned wait for the window until then.
pub(crate) fn request_window(folders: &[PathBuf], files: &[PathBuf]) -> Result<WindowId, String> {
    let ctx = CONTEXT.get().ok_or("the editor has not started")?;
    let id = WindowId::next();
    directory::register(id);
    work::lock(&PENDING_WINDOWS).push((id, NewWindow::new(folders, files)));
    ctx.request_repaint_of(ViewportId::ROOT);
    Ok(id)
}

/// The stage of a window's life.
enum State {
    /// The window waits for the first frame of its viewport to open.
    Waiting(Box<NewWindow>),
    Open(Box<Root>),
    /// The window closed on its last frame, and waits for the app to end what it ran.
    Closed(Box<Root>),
}

/// A window and the viewport that it draws in.
struct Slot {
    id: WindowId,
    viewport: ViewportId,
    state: Arc<Mutex<State>>,
    /// Where the window opens. It is set once, so that a later move of ROOT does not move the window.
    at: Option<egui::Pos2>,
    /// The inner size that the window opens at.
    size: egui::Vec2,
    /// Whether the app brings the window forward in its turn among the others.
    in_turn: bool,
}

impl Slot {
    /// Adds the window to the directory with the files that it opens.
    ///
    /// A run of `ded` then finds the window before its first frame.
    fn new(id: WindowId, viewport: ViewportId, window: NewWindow) -> Slot {
        directory::register(id);
        match (&window.target, window.wait) {
            (Some(file), true) => directory::await_file(id, file.clone()),
            _ => {
                let paths = window.target.iter().chain(&window.open);
                directory::show_files(id, paths.filter(|path| path.is_file()).cloned().collect());
            }
        }
        let at = window.at.map(|at| crate::window::popout::points(at).to_pos2());
        let size = window.size.map_or(crate::window::WINDOW.into(), crate::window::popout::points);
        let state = Arc::new(Mutex::new(State::Waiting(Box::new(window))));
        Slot { id, viewport, state, at, size, in_turn: false }
    }
}

/// The state of the question that a Quit asks once.
enum Answer {
    Waiting,
    Cancelled,
    Chose(crate::window::Choice),
}

/// The most windows with unsaved changes that a Quit asks about one at a time.
const ASK_ONCE: usize = 4;

/// The step from one new window to the next, so that a new window does not hide another.
const CASCADE: egui::Vec2 = egui::vec2(28.0, 28.0);

/// A restart whose new build has yet to open.
struct Restart {
    /// The start of the new build. It ends once the new build has opened.
    start: work::Work<()>,
    /// The windows that go to the new build.
    windows: Vec<WindowId>,
}

/// A toast about a new build that only the front window shows.
enum BuildToast {
    /// The offer to restart in the new build.
    Offer,
    /// The wait for the new build to open.
    Restarting,
    /// The message of a restart that failed.
    Failed(String),
}

impl BuildToast {
    fn push(&self, root: &mut Root) {
        match self {
            BuildToast::Offer => root.offer_restart(),
            BuildToast::Restarting => {
                root.window.shared.toasts.push_lasting(crate::window::RESTARTING);
            }
            BuildToast::Failed(message) => {
                root.window.shared.toasts.push(Err(message.clone()));
            }
        }
    }

    fn take_back(&self, root: &mut Root) {
        let toasts = &mut root.window.shared.toasts;
        match self {
            BuildToast::Offer => toasts.take_back_action(crate::window::RESTART),
            BuildToast::Restarting => toasts.take_back_message(crate::window::RESTARTING),
            BuildToast::Failed(message) => toasts.take_back_message(message),
        }
    }

    fn is_shown(&self, root: &Root) -> bool {
        let toasts = &root.window.shared.toasts;
        match self {
            BuildToast::Offer => toasts.has_action(crate::window::RESTART),
            BuildToast::Restarting => toasts.has_message(crate::window::RESTARTING),
            BuildToast::Failed(message) => toasts.has_message(message),
        }
    }
}

/// The windows of the process, and what they share.
pub struct App {
    /// The windows. The first draws in ROOT.
    slots: Vec<Slot>,
    /// The socket that runs of `ded` reach the app on.
    listener: Option<Listener>,
    /// The watch on the editor's own executable. A new build in its place offers a restart.
    executable: Option<crate::system::Executable>,
    relaunch: Arc<Relaunch>,
    /// The restart that waits for its new build to open.
    restarting: Option<Restart>,
    /// The build of [`crate::system::Executable::build`] that the app last offered a restart in.
    offered_build: u64,
    /// The toasts about a new build that no person has closed and the windows that show them.
    build_toasts: Vec<(BuildToast, Option<WindowId>)>,
    /// The window that the menu's Quit closes now.
    quitting: Option<WindowId>,
    /// The batch that the Quit gives to the windows it closes.
    quit_batch: Option<u64>,
    /// The window that asks once whether a Quit reviews or loses the unsaved changes of many windows.
    asking_once: Option<WindowId>,
    /// The windows that the app brings forward in order once every window shows.
    raising: std::collections::VecDeque<WindowId>,
}

impl App {
    /// Starts the app with a window for each of `windows`, and with a window of no folder for no windows.
    ///
    /// The last of several windows opens in front, and the others stack behind it in their order.
    pub fn new(
        ctx: &egui::Context,
        windows: Vec<NewWindow>,
        listener: Option<Listener>,
        relaunch: Arc<Relaunch>,
    ) -> App {
        let _ = CONTEXT.set(ctx.clone());
        #[cfg(target_os = "macos")]
        crate::system::menu::install(ctx);
        #[cfg(target_os = "macos")]
        crate::system::menu::unmovable();
        let mut windows = windows.into_iter();
        let first = windows.next().unwrap_or_default();
        let id = WindowId::next();
        let mut slots = vec![Slot::new(id, ViewportId::ROOT, first)];
        for window in windows {
            let id = WindowId::next();
            slots.push(Slot::new(id, viewport_for(id), window));
        }
        // The system creates the windows in no set order, so each takes its turn once all of them show.
        let several = slots.len() > 1;
        slots.iter_mut().for_each(|slot| slot.in_turn = several);
        let raising = slots.iter().filter(|slot| slot.in_turn).map(|slot| slot.id).collect();
        let executable = std::env::current_exe().ok().map(|exe| {
            let ctx = ctx.clone();
            let wake = move || ctx.request_repaint_of(ViewportId::ROOT);
            crate::system::Executable::watch(exe, crate::system::restart::INTERVAL, wake)
        });
        App {
            slots,
            listener,
            executable,
            relaunch,
            restarting: None,
            offered_build: 0,
            build_toasts: Vec::new(),
            quitting: None,
            quit_batch: None,
            asking_once: None,
            raising,
        }
    }

    /// Opens `window` in a viewport of its own, and gives the window's id.
    fn open_window(&mut self, window: NewWindow) -> WindowId {
        let id = WindowId::next();
        self.slots.push(Slot::new(id, viewport_for(id), window));
        id
    }

    /// Sends the paths of a run of `ded` to the windows that have them, and opens the rest in a new window.
    fn arrived(&mut self, incoming: Incoming) {
        match incoming {
            Incoming::Open { paths, marks, here } => {
                let sent = |path: &PathBuf| Sent { path: path.clone(), marks: marks.clone() };
                let unopened: Vec<PathBuf> = (paths.iter())
                    .filter(|path| {
                        let window = directory::nearest(path, None);
                        !window.is_some_and(|window| {
                            directory::post(window, Arrival::Open(sent(path)))
                        })
                    })
                    .cloned()
                    .collect();
                if paths.is_empty() || !unopened.is_empty() {
                    self.open_window(NewWindow { marks, here, ..NewWindow::showing(unopened) });
                }
            }
            // A run of `ded --wait` has a window of its own. The editor that the run started already has it.
            Incoming::Wait(sent, waiter) => {
                let window = directory::claim(&sent.path).unwrap_or_else(|| {
                    let Sent { path, marks } = sent.clone();
                    let id = self.open_window(NewWindow {
                        target: Some(path),
                        marks,
                        wait: true,
                        ..NewWindow::default()
                    });
                    directory::claim(&sent.path);
                    id
                });
                directory::wait(window, waiter);
            }
        }
    }

    /// Hands every window over to the new build at its place and size, and starts the new build off the frame.
    ///
    /// A window of `ded --wait` refuses the restart and comes to the front.
    ///
    /// The windows go from the back to the front, as they last had the focus. A window that cannot write its backups
    /// keeps the app running, with every window as it was.
    fn restart(&mut self, ctx: &egui::Context) {
        if self.restarting.is_some() {
            return;
        }
        // The click closed the offer, so the app offers the build again in case the restart fails.
        self.offered_build = 0;
        // A run of `ded --wait` cannot wait on a window of the new build, and would go on before its file is saved.
        let waits = |slot: &Slot| matches!(&*work::lock(&slot.state), State::Open(root) if root.window.waiting);
        if let Some(slot) = self.slots.iter().find(|slot| waits(slot)) {
            if let State::Open(root) = &mut *work::lock(&slot.state) {
                let why = "Close this window of `ded --wait` before the restart".to_string();
                root.window.shared.toasts.push(Err(why));
            }
            crate::window::raise(ctx, slot.viewport);
            return ctx.request_repaint_of(slot.viewport);
        }
        if !RESTART_CONFIRMED.swap(false, Ordering::AcqRel) && self.ask_restart(ctx) {
            return;
        }
        let mut windows = Vec::new();
        let mut relaunching: Vec<WindowId> = Vec::new();
        let mut failed = None;
        for slot in &self.slots {
            let mut state = work::lock(&slot.state);
            let root = match &mut *state {
                State::Open(root) => root,
                // A window that has yet to open takes the focus as it opens.
                State::Waiting(window) => {
                    windows.push((u64::MAX, NewWindow::clone(window)));
                    continue;
                }
                State::Closed(_) => continue,
            };
            match root.hand_over() {
                Ok(mut window) => {
                    let rects =
                        |i: &egui::InputState| (i.viewport().outer_rect, i.viewport().inner_rect);
                    let (outer, inner) = ctx.input_for(slot.viewport, rects);
                    let whole = crate::window::popout::whole;
                    window.at = outer.map(|outer| whole(outer.min.to_vec2()));
                    window.size = inner.map(|inner| whole(inner.size()));
                    windows.push((root.raised, window));
                    relaunching.push(slot.id);
                }
                Err(why) => {
                    failed = Some(why);
                    break;
                }
            }
        }
        windows.sort_by_key(|(raised, _)| *raised);
        let windows: Vec<NewWindow> = windows.into_iter().map(|(_, window)| window).collect();
        // The new build listens on the socket that this app lets go of first.
        drop(self.listener.take());
        if let Some(why) = failed {
            return self.restart_failed(ctx, &relaunching, &why);
        }
        self.take_back_build_toasts(ctx, |_| true);
        self.build_toasts.push((BuildToast::Restarting, None));
        self.slots.iter().for_each(|slot| ctx.request_repaint_of(slot.viewport));
        // The new build takes the pinned tile of the Dock only where no other editor has it.
        crate::system::desktop::show_in_dock(false);
        let relaunch = Arc::clone(&self.relaunch);
        let start = work::Work::start(ctx, None, move |_| relaunch(&windows));
        self.restarting = Some(Restart { start, windows: relaunching });
    }

    /// Asks in the front window before a restart stops running commands, and gives whether it asks.
    fn ask_restart(&self, ctx: &egui::Context) -> bool {
        let mut running = Vec::new();
        let mut front = None;
        for slot in &self.slots {
            let State::Open(root) = &*work::lock(&slot.state) else { continue };
            if !root.window.shared.platform.shells_outlive_restart {
                running.extend(root.extensions.terminals.commands_running());
            }
            if front.is_none_or(|(raised, _)| root.raised >= raised) {
                front = Some((root.raised, slot));
            }
        }
        let Some((_, slot)) = front.filter(|_| !running.is_empty()) else { return false };
        if let State::Open(root) = &mut *work::lock(&slot.state) {
            root.restart_question = Some(running);
        }
        crate::window::paint_hidden(ctx, slot.viewport);
        true
    }

    /// Quits once the new build of a restart has opened, and takes the windows back where it could not.
    fn finish_restart(&mut self, ctx: &egui::Context) {
        let Some(Restart { start, .. }) = &mut self.restarting else { return };
        start.take();
        let Some(outcome) = start.outcome().cloned() else { return };
        let Some(Restart { windows, .. }) = self.restarting.take() else { return };
        if outcome != work::Outcome::Done {
            return self.restart_failed(ctx, &windows, &outcome.why());
        }
        // A window that opened since the handover closes too, and keeps its backups.
        for slot in &self.slots {
            if let State::Open(root) = &mut *work::lock(&slot.state) {
                (root.restarting, root.quitting) = (true, true);
            }
        }
        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Close);
    }

    /// Reclaims the shells and locks that the windows of `relaunching` gave up, and toasts why the restart failed.
    fn restart_failed(&mut self, ctx: &egui::Context, relaunching: &[WindowId], why: &str) {
        crate::system::desktop::show_in_dock(true);
        self.listener = Listener::listen(crate::address(), wake).ok();
        self.take_back_build_toasts(ctx, |_| true);
        self.build_toasts.push((BuildToast::Failed(format!("Could not restart\n{why}")), None));
        for slot in self.slots.iter().filter(|slot| relaunching.contains(&slot.id)) {
            if let State::Open(root) = &mut *work::lock(&slot.state) {
                root.take_back_handover();
                // This runs in ROOT's pass, so the shells that are read again would wake ROOT.
                let waker = work::Waker::with_viewport(ctx, slot.viewport);
                root.extensions.terminals.wake_for(&waker);
            }
        }
        self.slots.iter().for_each(|slot| ctx.request_repaint_of(slot.viewport));
    }

    /// Goes on to the next window once the window that a Quit closes has gone, and stops the Quit where it stays open.
    ///
    /// ROOT's window closes last, so that a window never moves into ROOT while the app quits.
    fn advance_quit(&mut self, ctx: &egui::Context) {
        let Some(id) = self.quitting else { return };
        let Some(slot) = self.slots.iter().find(|slot| slot.id == id) else {
            return self.close_next(ctx);
        };
        let cancelled = match &mut *work::lock(&slot.state) {
            State::Open(root) if root.close_seen && !root.quitting && !root.closing() => {
                (root.close_seen, root.quit_batch) = (false, None);
                true
            }
            _ => false,
        };
        if cancelled {
            (self.quitting, self.quit_batch) = (None, None);
        }
    }

    /// Starts a Quit.
    ///
    /// The Quit first asks once where more than [`ASK_ONCE`] windows have unsaved changes.
    fn start_quit(&mut self, ctx: &egui::Context) {
        // A Quit in the window of a run of `ded --wait` closes that window alone, as a message of git is done.
        let key = crate::window::bar::key_viewport();
        let waiting = |slot: &&Slot| matches!(&*work::lock(&slot.state), State::Open(root) if root.window.waiting);
        if let Some(slot) = self.slots.iter().find(|slot| slot.viewport == key).filter(waiting) {
            ctx.send_viewport_cmd_to(slot.viewport, ViewportCommand::Close);
            return ctx.request_repaint_of(slot.viewport);
        }
        self.quit_batch = Some(crate::features::recents::batch_now());
        let unsaved = (self.slots.iter())
            .filter(|slot| matches!(&*work::lock(&slot.state), State::Open(root) if root.window.tabs.any_dirty()))
            .count();
        if unsaved <= ASK_ONCE {
            return self.close_next(ctx);
        }
        let key = crate::window::bar::key_viewport();
        let open = |slot: &&Slot| matches!(*work::lock(&slot.state), State::Open(_));
        let keyed = self.slots.iter().filter(open).find(|slot| slot.viewport == key);
        let Some(slot) = keyed.or_else(|| self.slots.iter().find(open)) else {
            return self.close_next(ctx);
        };
        if let State::Open(root) = &mut *work::lock(&slot.state) {
            root.quit_all_question = Some(unsaved);
        }
        self.asking_once = Some(slot.id);
        crate::window::paint_hidden(ctx, slot.viewport);
    }

    /// Acts on the answer to the question of [`App::start_quit`], and forgets the question once it is cancelled.
    fn ask_once(&mut self, ctx: &egui::Context) {
        use crate::window::{Choice, Unsaved};
        let Some(id) = self.asking_once else { return };
        let answer = match self.slots.iter().find(|slot| slot.id == id) {
            None => Answer::Cancelled,
            Some(slot) => match &mut *work::lock(&slot.state) {
                State::Open(root) => match root.quit_all_answer.take() {
                    Some(choice) => Answer::Chose(choice),
                    None if root.quit_all_question.is_some() => Answer::Waiting,
                    None if root.window.modal.asks(&Unsaved::QuitAll) => Answer::Waiting,
                    None => Answer::Cancelled,
                },
                _ => Answer::Cancelled,
            },
        };
        if matches!(answer, Answer::Waiting) {
            return;
        }
        self.asking_once = None;
        if let Answer::Chose(choice) = answer {
            if choice == Choice::Other {
                for slot in &self.slots {
                    if let State::Open(root) = &mut *work::lock(&slot.state) {
                        root.quitting = true;
                    }
                }
            }
            self.close_next(ctx);
        }
    }

    /// Sends a close to the newest window that is open.
    fn close_next(&mut self, ctx: &egui::Context) {
        let batch = self.quit_batch;
        let next = self.slots.iter().rev().find(|slot| match &mut *work::lock(&slot.state) {
            State::Open(root) => {
                (root.close_seen, root.quit_batch) = (false, batch);
                true
            }
            _ => false,
        });
        self.quitting = next.map(|slot| slot.id);
        if let Some(slot) = next {
            ctx.send_viewport_cmd_to(slot.viewport, ViewportCommand::Close);
            crate::window::paint_hidden(ctx, slot.viewport);
        }
    }

    /// Ends what each window that closed ran, and lets go of its viewport.
    fn bury(&mut self) {
        self.slots.retain(|slot| {
            if slot.viewport == ViewportId::ROOT {
                return true;
            }
            let mut state = work::lock(&slot.state);
            let State::Closed(root) = &mut *state else { return true };
            close(root, slot.viewport);
            false
        });
    }

    /// Moves the window of the second slot into ROOT after the window that ROOT drew has closed.
    ///
    /// ROOT then stands where the moved window stood, at its size.
    fn promote(&mut self, ctx: &egui::Context) {
        let moved = self.slots.remove(1);
        let state =
            std::mem::replace(&mut *work::lock(&moved.state), State::Waiting(Box::default()));
        let state = match state {
            State::Open(mut root) => {
                root.forget_title();
                crate::views::web::close_viewport(moved.viewport);
                work::move_viewport(moved.viewport, ViewportId::ROOT);
                State::Open(root)
            }
            other => other,
        };
        let (outer, inner) =
            ctx.input_for(moved.viewport, |i| (i.viewport().outer_rect, i.viewport().inner_rect));
        if let Some(outer) = outer {
            ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::OuterPosition(outer.min));
        }
        if let Some(inner) = inner {
            ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::InnerSize(inner.size()));
        }
        crate::window::bar::forget_key(moved.viewport);
        // The window's ids start from the root of ROOT from now on, so what it stored under the old ones is lost.
        ui::forget_window(ctx, moved.viewport);
        crate::system::desktop::forget_native_window(moved.viewport);
        let state = Arc::new(Mutex::new(state));
        let (id, size, in_turn) = (moved.id, moved.size, moved.in_turn);
        self.slots[0] = Slot { id, viewport: ViewportId::ROOT, state, at: None, size, in_turn };
    }

    /// Draws the window in ROOT, and acts on its close.
    fn draw_root(&mut self, ui: &mut egui::Ui, native: Option<&impl HasWindowHandle>) {
        let ctx = ui.ctx().clone();
        let closed = {
            let slot = &self.slots[0];
            let mut state = work::lock(&slot.state);
            let Some(root) = open(&mut state, &ctx, slot.id, slot.in_turn) else { return };
            root.frame(ui, native);
            take_requests(root);
            if root.closes {
                return_from_wait(root);
            }
            root.closes.then_some(root.restarting)
        };
        let Some(restarting) = closed else { return };
        if restarting {
            return;
        }
        let others = self
            .slots
            .iter()
            .skip(1)
            .any(|slot| !matches!(*work::lock(&slot.state), State::Closed(_)));
        if !others {
            return;
        }
        ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        if let State::Open(root) = &mut *work::lock(&self.slots[0].state) {
            close(root, ViewportId::ROOT);
        }
        self.bury();
        if self.slots.len() > 1 {
            self.promote(&ctx);
        }
    }

    /// Shows each other window in its own viewport.
    fn show_others(&mut self, ctx: &egui::Context) {
        let root = ctx.input_for(ViewportId::ROOT, |i| i.viewport().outer_rect);
        for (k, slot) in self.slots.iter_mut().enumerate().skip(1) {
            if slot.at.is_none() {
                slot.at = root.map(|root| root.min + CASCADE * k as f32);
            }
            let (state, id, in_turn) = (Arc::clone(&slot.state), slot.id, slot.in_turn);
            let mut builder = egui::ViewportBuilder::default()
                .with_title(crate::system::desktop::title(slot.viewport))
                .with_inner_size(slot.size)
                .with_fullsize_content_view(true)
                .with_titlebar_shown(false)
                .with_title_shown(false)
                .with_transparent(true);
            if let Some(at) = slot.at {
                builder = builder.with_position(at);
            }
            ctx.show_viewport_deferred(slot.viewport, builder, move |ui, _| {
                let ctx = ui.ctx().clone();
                let mut state = work::lock(&state);
                if matches!(*state, State::Closed(_)) {
                    return;
                }
                let Some(root) = open(&mut state, &ctx, id, in_turn) else { return };
                let native = crate::system::desktop::native_window(&ctx);
                root.frame(ui, native.as_ref());
                take_requests(root);
                if root.closes {
                    return_from_wait(root);
                    let State::Open(root) =
                        std::mem::replace(&mut *state, State::Waiting(Box::default()))
                    else {
                        return;
                    };
                    *state = State::Closed(root);
                    // A run of `ded` that arrives before the app ends the window goes to another window.
                    directory::remove(id);
                    ctx.request_repaint_of(ViewportId::ROOT);
                }
            });
        }
    }
}

impl eframe::App for App {
    /// Clears to nothing so that the toasts' rounded corners show the page under them.
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    /// Handles the requests to the app.
    ///
    /// eframe calls this function even while every window is hidden or covered.
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.requests(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.update(ui, Some(&*frame));
    }

    fn on_exit(&mut self) {
        self.exit();
    }
}

impl App {
    /// Handles the runs of `ded` and the requests of the windows.
    ///
    /// A new build of the editor offers a restart in the front window.
    fn requests(&mut self, ctx: &egui::Context) {
        // A window that closed is buried here too, so that a Quit goes on while ROOT is hidden and draws no frame.
        self.bury();
        let windows = self.slots.len();
        let incoming = self.listener.as_ref().map(Listener::take).unwrap_or_default();
        incoming.into_iter().for_each(|incoming| self.arrived(incoming));
        #[cfg(target_os = "macos")]
        {
            let paths = crate::system::finder::take();
            if !paths.is_empty() {
                self.arrived(Incoming::Open { paths, marks: String::new(), here: None });
            }
        }
        for (id, window) in std::mem::take(&mut *work::lock(&PENDING_WINDOWS)) {
            self.slots.push(Slot::new(id, viewport_for(id), window));
        }
        if self.slots.len() > windows {
            // ROOT opens a new window in a frame of its own.
            crate::window::paint_hidden(ctx, ViewportId::ROOT);
        }
        if RESTART.swap(false, Ordering::AcqRel) {
            self.restart(ctx);
        }
        self.finish_restart(ctx);
        // A restart that failed on this frame is offered again.
        if self.restarting.is_none() {
            self.offer_build(ctx);
        }
        self.move_build_toasts(ctx);
        let idle = self.quitting.is_none() && self.asking_once.is_none();
        if crate::window::bar::QUIT_ALL.swap(false, Ordering::AcqRel) && idle {
            self.start_quit(ctx);
        }
        self.ask_once(ctx);
        self.advance_quit(ctx);
        self.raise_next(ctx);
    }

    /// Offers a restart once for each new build.
    fn offer_build(&mut self, ctx: &egui::Context) {
        let build = self.executable.as_ref().map_or(0, crate::system::Executable::build);
        if self.offered_build != build {
            self.offered_build = build;
            self.take_back_build_toasts(ctx, |toast| matches!(toast, BuildToast::Offer));
            self.build_toasts.push((BuildToast::Offer, None));
        }
    }

    /// Takes back each toast about a new build that `which` picks.
    fn take_back_build_toasts(&mut self, ctx: &egui::Context, which: impl Fn(&BuildToast) -> bool) {
        for (toast, shown_in) in std::mem::take(&mut self.build_toasts) {
            if !which(&toast) {
                self.build_toasts.push((toast, shown_in));
            } else if let Some(id) = shown_in {
                self.with_open(ctx, id, |root| toast.take_back(root));
            }
        }
    }

    /// Moves the toasts about a new build to the open window that last had the focus.
    ///
    /// A window of `ded --wait` never shows them, because a restart is refused until that window closes.
    fn move_build_toasts(&mut self, ctx: &egui::Context) {
        if self.build_toasts.is_empty() {
            return;
        }
        let mut front = None;
        for slot in &self.slots {
            if let State::Open(root) = &*work::lock(&slot.state) {
                // A toast that its window no longer shows was closed, so no other window shows it again.
                self.build_toasts
                    .retain(|(toast, shown_in)| *shown_in != Some(slot.id) || toast.is_shown(root));
                if !root.window.waiting && front.is_none_or(|(raised, _)| root.raised >= raised) {
                    front = Some((root.raised, slot.id));
                }
            }
        }
        let front = front.map(|(_, id)| id);
        for (toast, shown_in) in std::mem::take(&mut self.build_toasts) {
            if shown_in != front {
                if let Some(id) = shown_in {
                    self.with_open(ctx, id, |root| toast.take_back(root));
                }
                if let Some(id) = front {
                    self.with_open(ctx, id, |root| toast.push(root));
                }
            }
            self.build_toasts.push((toast, front));
        }
    }

    /// Applies `change` to the window `id` if the window is open, and repaints the window.
    fn with_open(&self, ctx: &egui::Context, id: WindowId, change: impl FnOnce(&mut Root)) {
        let Some(slot) = self.slots.iter().find(|slot| slot.id == id) else { return };
        if let State::Open(root) = &mut *work::lock(&slot.state) {
            change(root);
            ctx.request_repaint_of(slot.viewport);
        }
    }

    /// Brings the next window of [`App::raising`] forward once every window has drawn its own first frames.
    ///
    /// The system orders the windows as it carries out the focus of one frame at a time.
    fn raise_next(&mut self, ctx: &egui::Context) {
        if self.raising.is_empty() {
            return;
        }
        ctx.request_repaint_of(ViewportId::ROOT);
        let shown = |slot: &Slot| match &*work::lock(&slot.state) {
            State::Open(root) => root.focus_frames == 0,
            State::Waiting(_) => false,
            State::Closed(_) => true,
        };
        if !self.slots.iter().all(shown) {
            return;
        }
        let next = self.raising.pop_front();
        if let Some(slot) = self.slots.iter().find(|slot| Some(slot.id) == next) {
            ctx.send_viewport_cmd_to(slot.viewport, ViewportCommand::Focus);
        }
    }

    /// Draws the window in ROOT and shows each other window.
    ///
    /// The webviews of ROOT's window are children of `native`.
    fn update(&mut self, ui: &mut egui::Ui, native: Option<&impl HasWindowHandle>) {
        let ctx = ui.ctx().clone();
        self.bury();
        self.draw_root(ui, native);
        self.show_others(&ctx);
    }

    /// Closes every window and ends every process that the editor started.
    fn exit(&mut self) {
        // The system may end the app with every window open, and the windows then reopen together.
        let batch = self.quit_batch.unwrap_or_else(crate::features::recents::batch_now);
        // The commands of every window end at the same time.
        for slot in &self.slots {
            if let State::Open(root) | State::Closed(root) = &mut *work::lock(&slot.state)
                && !root.restarting
            {
                let limits = root.window.shared.limits;
                root.extensions.terminals.end_commands(&limits);
            }
        }
        for slot in &self.slots {
            let mut state = work::lock(&slot.state);
            if let State::Open(root) | State::Closed(root) = &mut *state {
                root.quit_batch.get_or_insert(batch);
                close(root, slot.viewport);
                root.flush_stores();
            }
        }
        crate::views::web::close_all();
        let ctx = CONTEXT.get().cloned().unwrap_or_default();
        work::end_all(work::limits(&ctx).quit_grace);
    }
}

/// Hashes the window `id` into a viewport that no other window has.
fn viewport_for(id: WindowId) -> ViewportId {
    ViewportId::from_hash_of(("window", id))
}

/// Opens the window of `state` on its first frame, and gives the open window.
///
/// A window that is not `in_turn` takes the focus on its first frames.
fn open<'s>(
    state: &'s mut State,
    ctx: &egui::Context,
    id: WindowId,
    in_turn: bool,
) -> Option<&'s mut Root> {
    if let State::Waiting(window) = state {
        let mut root = Box::new(crate::start_window(ctx, id, *std::mem::take(window)));
        root.focus_frames = 2;
        // The app in front is still the one that ran `ded --wait`, because the window takes the focus after this frame.
        if root.window.waiting {
            root.wait_from = crate::system::desktop::front_app();
        }
        *state = State::Open(root);
        // The app offers a restart in the new window where a new build came before it.
        ctx.request_repaint_of(ViewportId::ROOT);
        // The window's native window exists by its first frame, and moves only by the page's title bar.
        #[cfg(target_os = "macos")]
        crate::system::menu::unmovable();
    }
    let (State::Open(root) | State::Closed(root)) = state else { return None };
    // macOS leaves a new window of a running app behind the app in front, such as the terminal that ran `ded`. A
    // window is not visible on its first frame, and a focus then does nothing, so the second frame focuses it again.
    if root.focus_frames > 0 {
        root.focus_frames -= 1;
        if !in_turn {
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
        ctx.request_repaint();
    }
    if ctx.input(|i| i.focused) {
        let last = FOCUSED_FRAMES.fetch_add(1, Ordering::Relaxed);
        // The app moves the toast about a new build to a window that comes to the front.
        if root.raised != last {
            ctx.request_repaint_of(ViewportId::ROOT);
        }
        root.raised = last + 1;
    }
    Some(root)
}

/// Passes on to the app the requests of `root` for every window.
fn take_requests(root: &mut Root) {
    let confirmed = std::mem::take(&mut root.restart_confirmed);
    if std::mem::take(&mut root.restart_requested) || confirmed {
        RESTART_CONFIRMED.store(confirmed, Ordering::Release);
        RESTART.store(true, Ordering::Release);
        wake();
    }
}

/// Brings back the app that ran `ded --wait` once the window for the run closes.
///
/// The window still exists on the frame of its close, so macOS does not bring another window of the editor forward.
fn return_from_wait(root: &mut Root) {
    if let Some(pid) = root.wait_from.take() {
        crate::system::desktop::return_to(pid);
    }
}

/// Ends what `root` ran, and closes the webviews of `viewport`.
fn close(root: &mut Root, viewport: ViewportId) {
    crate::views::web::close_viewport(viewport);
    ui::forget_window(&root.window.ctx, viewport);
    crate::window::bar::forget_key(viewport);
    if viewport != ViewportId::ROOT {
        crate::system::desktop::forget_native_window(viewport);
    }
    root.close();
}

#[cfg(test)]
mod tests {
    use egui::{ViewportEvent, ViewportInfo};
    use ui::testing::{Screen, Screenshot};

    use super::*;
    use crate::system::desktop::NativeWindow;
    use crate::testing::{folder, soon};

    struct Running {
        screen: Screen,
        app: App,
        /// The viewports whose windows the system asks to close on the next frame.
        closing: Vec<ViewportId>,
        /// The events of the next frame of each viewport.
        pressing: Vec<(ViewportId, Vec<egui::Event>)>,
        /// The only viewport with the focus, or none where each has the focus on its own pass.
        focus: Option<ViewportId>,
        /// The starts of a new build that a restart tried.
        relaunches: Arc<std::sync::atomic::AtomicUsize>,
        /// The windows that the last restart gave the new build.
        new_build: Arc<Mutex<Vec<NewWindow>>>,
    }

    impl Running {
        fn new(windows: Vec<NewWindow>) -> Running {
            let screen = Screen::new(egui::vec2(1280.0, 840.0));
            screen.ctx.set_embed_viewports(false);
            let relaunches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let (tried, new_build) = (Arc::clone(&relaunches), Arc::new(Mutex::new(Vec::new())));
            let new_build_windows = Arc::clone(&new_build);
            let relaunch = Arc::new(move |windows: &[NewWindow]| {
                tried.fetch_add(1, Ordering::Relaxed);
                *work::lock(&new_build_windows) = windows.to_vec();
                Err("a test does not restart".to_string())
            });
            let app = App::new(&screen.ctx, windows, None, relaunch);
            let (closing, pressing) = (Vec::new(), Vec::new());
            Running { screen, app, closing, pressing, focus: None, relaunches, new_build }
        }

        fn input(&mut self, viewport: ViewportId, viewports: &[ViewportId]) -> egui::RawInput {
            let at = self.pressing.iter().position(|(id, _)| *id == viewport);
            let events = at.map(|at| self.pressing.remove(at).1).unwrap_or_default();
            let mut input = ui::testing::input_at(self.screen.size, events);
            input.viewport_id = viewport;
            input.focused = self.focus.is_none_or(|focus| focus == viewport);
            for (k, &id) in viewports.iter().enumerate() {
                let at = egui::pos2(40.0 * k as f32, 30.0 * k as f32);
                let rect = egui::Rect::from_min_size(at, self.screen.size);
                let mut info = ViewportInfo {
                    focused: Some(id == self.focus.unwrap_or(viewport)),
                    outer_rect: Some(rect),
                    inner_rect: Some(rect),
                    ..Default::default()
                };
                if id == viewport && self.closing.contains(&id) {
                    info.events.push(ViewportEvent::Close);
                }
                input.viewports.insert(id, info);
            }
            input
        }

        /// Draws a pass of ROOT and then a pass of every other window. It returns what each viewport painted.
        fn frame(&mut self) -> Vec<(ViewportId, Screenshot, Vec<ViewportCommand>)> {
            let mut viewports: Vec<ViewportId> =
                self.app.slots.iter().map(|s| s.viewport).collect();
            viewports.insert(0, ViewportId::ROOT);
            viewports.dedup();
            let input = self.input(ViewportId::ROOT, &viewports);
            let app = &mut self.app;
            let ctx = self.screen.ctx.clone();
            let (shot, outputs) = ui::testing::pass(&ctx, input, |ui| {
                app.requests(ui.ctx());
                app.update(ui, None::<&NativeWindow>);
            });
            let commands =
                |outputs: &std::collections::BTreeMap<ViewportId, egui::ViewportOutput>, id| {
                    outputs.get(&id).map(|o| o.commands.clone()).unwrap_or_default()
                };
            // eframe turns a close that a pass sends into a request to close on the window's next frame.
            let mut next: Vec<ViewportId> = Vec::new();
            let closes = |next: &mut Vec<ViewportId>,
                          outputs: &std::collections::BTreeMap<
                ViewportId,
                egui::ViewportOutput,
            >| {
                let closed =
                    outputs.iter().filter(|(_, o)| o.commands.contains(&ViewportCommand::Close));
                next.extend(closed.map(|(&id, _)| id));
            };
            closes(&mut next, &outputs);
            let mut shots = vec![(ViewportId::ROOT, shot, commands(&outputs, ViewportId::ROOT))];
            viewports
                .extend(outputs.keys().filter(|id| !viewports.contains(id)).collect::<Vec<_>>());
            for (&id, output) in &outputs {
                let Some(callback) =
                    output.viewport_ui_cb.clone().filter(|_| id != ViewportId::ROOT)
                else {
                    continue;
                };
                let input = self.input(id, &viewports);
                let (shot, output) = ui::testing::pass(&ctx, input, |ui| callback(ui));
                closes(&mut next, &output);
                let sent = [commands(&outputs, id), commands(&output, id)].concat();
                shots.push((id, shot, sent));
            }
            next.dedup();
            self.closing = next;
            shots
        }

        /// Draws frames until `done` is true of what they painted.
        fn until(
            &mut self,
            done: impl Fn(&[(ViewportId, Screenshot, Vec<ViewportCommand>)]) -> bool,
        ) {
            soon(|| done(&self.frame()));
        }
    }

    fn on(path: &std::path::Path) -> NewWindow {
        NewWindow { target: Some(path.to_path_buf()), ..NewWindow::default() }
    }

    fn shows(
        shots: &[(ViewportId, Screenshot, Vec<ViewportCommand>)],
        viewport: ViewportId,
        text: &str,
    ) -> bool {
        shots.iter().any(|(id, shot, _)| *id == viewport && shot.has(text))
    }

    #[test]
    fn each_window_of_the_app_draws_its_own_folder_in_a_viewport_of_its_own() {
        let (first, second) = (
            folder("app-first", &[("first.txt", "")]),
            folder("app-second", &[("second.txt", "")]),
        );
        let mut running = Running::new(vec![on(&first), on(&second)]);
        let other = running.app.slots[1].viewport;
        running.until(|shots| {
            shows(shots, ViewportId::ROOT, "first.txt")
                && shows(shots, other, "second.txt")
                && !shows(shots, ViewportId::ROOT, "second.txt")
        });
        let ids: Vec<WindowId> = running.app.slots.iter().map(|slot| slot.id).collect();
        assert_eq!(directory::nearest(&first.join("first.txt"), None), Some(ids[0]));
        assert_eq!(directory::nearest(&second.join("second.txt"), None), Some(ids[1]));
    }

    #[test]
    fn several_windows_come_forward_in_their_order_with_the_last_in_front() {
        let folders = ["order-a", "order-b", "order-c"].map(|name| folder(name, &[]));
        let mut running = Running::new(folders.iter().map(|f| on(f)).collect());
        let viewports: Vec<ViewportId> = running.app.slots.iter().map(|s| s.viewport).collect();
        let mut raised = Vec::new();
        soon(|| {
            for (id, _, commands) in running.frame() {
                raised
                    .extend(commands.iter().filter(|c| **c == ViewportCommand::Focus).map(|_| id));
            }
            running.app.raising.is_empty()
        });
        assert_eq!(raised, viewports);
    }

    /// Points the app's watch at a file in place of the test's own executable, and gives the file.
    fn watch_build(running: &mut Running, name: &str) -> PathBuf {
        let exe = folder(name, &[("ded", "old")]).join("ded");
        let every = std::time::Duration::from_millis(20);
        running.app.executable = Some(crate::system::Executable::watch(exe.clone(), every, || {}));
        std::thread::sleep(every * 5);
        exe
    }

    /// Renames a new build over `exe`.
    fn install(exe: &std::path::Path, build: &str) {
        let new = exe.with_extension("new");
        std::fs::write(&new, build).unwrap();
        std::fs::rename(new, exe).unwrap();
    }

    const OFFER: &str = "Ded was updated";

    #[test]
    fn a_build_after_a_closed_offer_is_offered_again() {
        let mut running = Running::new(vec![on(&folder("offer-again", &[]))]);
        let exe = watch_build(&mut running, "offer-again-build");
        install(&exe, "first build");
        running.until(|shots| shows(shots, ViewportId::ROOT, OFFER));
        let shot = running.frame().remove(0).1;
        running.pressing.push((ViewportId::ROOT, shot.click(ui::icon::X)));
        running.until(|shots| !shows(shots, ViewportId::ROOT, OFFER));
        install(&exe, "second build");
        running.until(|shots| shows(shots, ViewportId::ROOT, OFFER));
    }

    /// Installs a new build and clicks the Restart that ROOT's window offers.
    fn click_restart(running: &mut Running, name: &str) {
        running.focus = Some(ViewportId::ROOT);
        let exe = watch_build(running, name);
        install(&exe, "new build");
        running.until(|shots| shows(shots, ViewportId::ROOT, OFFER));
        let shot = running.frame().remove(0).1;
        running.pressing.push((ViewportId::ROOT, shot.click("Restart")));
    }

    #[test]
    fn a_restart_that_fails_says_why_and_is_offered_again() {
        let mut running = Running::new(vec![on(&folder("restart-fails", &[]))]);
        click_restart(&mut running, "restart-fails-build");
        let tried = Arc::clone(&running.relaunches);
        running.until(|_| tried.load(Ordering::Relaxed) == 1);
        running.until(|shots| {
            shows(shots, ViewportId::ROOT, "Could not restart")
                && shows(shots, ViewportId::ROOT, OFFER)
        });
    }

    /// Has a restart end with what the sender gives, and counts the starts.
    fn slow_build(running: &mut Running) -> std::sync::mpsc::Sender<Result<(), String>> {
        let (sender, ends) = std::sync::mpsc::channel();
        let (ends, tried) = (Mutex::new(ends), Arc::clone(&running.relaunches));
        running.app.relaunch = Arc::new(move |_: &[NewWindow]| {
            tried.fetch_add(1, Ordering::Relaxed);
            work::lock(&ends).recv().unwrap()
        });
        sender
    }

    fn type_into_active(running: &Running, typed: &str) {
        let State::Open(root) = &mut *work::lock(&running.app.slots[0].state) else { panic!() };
        let path = root.window.tabs.active_path().cloned().unwrap();
        crate::testing::retype(&mut root.window.tabs.text(&path).unwrap(), typed);
    }

    #[test]
    fn a_window_takes_typing_while_a_restart_waits_and_keeps_it_when_the_restart_fails() {
        let root = folder("restart-typing", &[("a.txt", "before\n")]);
        let mut running = Running::new(vec![on(&root.join("a.txt"))]);
        running.until(|shots| shows(shots, ViewportId::ROOT, "before"));
        let build = slow_build(&mut running);
        click_restart(&mut running, "restart-typing-build");
        running.until(|shots| {
            shows(shots, ViewportId::ROOT, "Restarting…") && !shows(shots, ViewportId::ROOT, OFFER)
        });
        running.app.restart(&running.screen.ctx.clone());
        type_into_active(&running, "typed\n");
        running.until(|shots| shows(shots, ViewportId::ROOT, "typed"));
        build.send(Err("The new build took too long to open".into())).unwrap();
        running.until(|shots| {
            shows(shots, ViewportId::ROOT, "The new build took too long to open")
                && shows(shots, ViewportId::ROOT, OFFER)
                && shows(shots, ViewportId::ROOT, "typed")
                && !shows(shots, ViewportId::ROOT, "Restarting…")
        });
        assert_eq!(running.relaunches.load(Ordering::Relaxed), 1);
    }

    /// Counts the lines that the terminal of the window `id` has printed.
    #[cfg(unix)]
    fn ticks(running: &Running, id: WindowId) -> usize {
        let slot = running.app.slots.iter().find(|slot| slot.id == id).unwrap();
        let State::Open(root) = &*work::lock(&slot.state) else { return 0 };
        let path = root.window.tabs.active_path().map(ToString::to_string).unwrap_or_default();
        root.extensions.terminals.text(&path).lines().filter(|line| *line == "tick").count()
    }

    /// Starts a slow restart of two windows while a terminal in the second prints a line every 100 ms.
    #[cfg(unix)]
    fn restart_with_a_shell_in_the_second_window(
        name: &str,
    ) -> (Running, WindowId, std::sync::mpsc::Sender<Result<(), String>>) {
        let folders = ["first", "second"].map(|window| folder(&format!("{name}-{window}"), &[]));
        let mut running = Running::new(folders.iter().map(|f| on(f)).collect());
        let (id, viewport) = (running.app.slots[1].id, running.app.slots[1].viewport);
        running.until(|shots| shots.iter().any(|(shown, ..)| *shown == viewport));
        running.frame();
        if let State::Open(root) = &mut *work::lock(&running.app.slots[1].state) {
            let ctx = running.screen.ctx.clone();
            let shown = crate::window::On::Shown;
            root.run_command(&ctx, crate::window::Command::NewTerminal, shown);
        }
        running.frame();
        let line = "while kill -0 $PPID; do echo tick; sleep 0.1; done\r";
        running.pressing.push((viewport, vec![egui::Event::Paste(line.into())]));
        soon(|| {
            running.frame();
            ticks(&running, id) > 2
        });
        let build = slow_build(&mut running);
        running.app.restart(&running.screen.ctx.clone());
        running.until(|shots| shows(shots, viewport, "Restarting…"));
        (running, id, build)
    }

    #[test]
    #[cfg(unix)]
    fn a_window_that_moves_into_root_while_a_restart_waits_reads_its_shell_again_when_it_fails() {
        let (mut running, id, build) = restart_with_a_shell_in_the_second_window("restart-moved");
        running.closing.push(ViewportId::ROOT);
        soon(|| {
            running.frame();
            running.app.slots.len() == 1
        });
        assert_eq!(running.app.slots[0].id, id);
        let before = ticks(&running, id);
        build.send(Err("The new build ended early".into())).unwrap();
        running.until(|shots| {
            shows(shots, ViewportId::ROOT, "Could not restart")
                && !shows(shots, ViewportId::ROOT, "Restarting…")
        });
        soon(|| {
            running.frame();
            ticks(&running, id) > before + 10
        });
    }

    #[test]
    #[cfg(unix)]
    fn a_shell_wakes_its_own_window_after_a_restart_that_fails() {
        let (mut running, _, build) = restart_with_a_shell_in_the_second_window("restart-wakes");
        let viewport = running.app.slots[1].viewport;
        build.send(Err("The new build ended early".into())).unwrap();
        running.until(|shots| shows(shots, viewport, "Could not restart"));
        // A frame asks for others on this thread, and a shell's output on the thread that reads the shell.
        let (woken, drawing) = (Arc::new(Mutex::new(0)), std::thread::current().id());
        let waking = Arc::clone(&woken);
        running.screen.ctx.set_request_repaint_callback(move |info| {
            if info.viewport_id == viewport && std::thread::current().id() != drawing {
                *work::lock(&waking) += 1;
            }
        });
        soon(|| {
            running.frame();
            *work::lock(&woken) > 10
        });
    }

    /// Opens two windows and requests a restart that would stop a command in the second.
    #[cfg(unix)]
    fn restart_that_stops_a_command(name: &str) -> (Running, Screenshot) {
        let folders = ["first", "second"].map(|window| folder(&format!("{name}-{window}"), &[]));
        let mut running = Running::new(folders.iter().map(|f| on(f)).collect());
        let viewport = running.app.slots[1].viewport;
        running.until(|shots| shots.iter().any(|(shown, ..)| *shown == viewport));
        let ctx = running.screen.ctx.clone();
        if let State::Open(root) = &mut *work::lock(&running.app.slots[1].state) {
            root.window.shared.platform.shells_outlive_restart = false;
            let shown = crate::window::On::Shown;
            root.run_command(&ctx, crate::window::Command::NewTerminal, shown);
        }
        running.frame();
        running.pressing.push((viewport, vec![egui::Event::Paste("sleep 60\r".into())]));
        soon(|| {
            running.frame();
            let State::Open(root) = &*work::lock(&running.app.slots[1].state) else {
                return false;
            };
            !root.extensions.terminals.commands_running().is_empty()
        });
        running.app.restart(&ctx);
        let mut question = None;
        soon(|| {
            let shots = running.frame();
            question =
                shots.into_iter().find(|(_, shot, _)| shot.has("Restarting stops the commands."));
            question.is_some()
        });
        assert_eq!(running.relaunches.load(Ordering::Relaxed), 0);
        let (viewport, shot, _) = question.unwrap();
        running.focus = Some(viewport);
        (running, shot)
    }

    #[test]
    #[cfg(unix)]
    fn a_restart_that_would_stop_a_command_goes_on_once_confirmed() {
        let (mut running, shot) = restart_that_stops_a_command("restart-stops");
        let viewport = running.focus.unwrap();
        running.pressing.push((viewport, shot.click("Terminate")));
        let tried = Arc::clone(&running.relaunches);
        running.until(|_| tried.load(Ordering::Relaxed) == 1);
    }

    #[test]
    #[cfg(unix)]
    fn a_restart_that_would_stop_a_command_does_not_start_once_cancelled() {
        let (mut running, shot) = restart_that_stops_a_command("restart-keeps");
        let viewport = running.focus.unwrap();
        running.pressing.push((viewport, shot.click("Cancel")));
        running.until(|shots| {
            !shots.iter().any(|(_, shot, _)| shot.has("Restarting stops the commands."))
        });
        for _ in 0..3 {
            running.frame();
        }
        assert_eq!(running.relaunches.load(Ordering::Relaxed), 0);
        assert!(running.app.restarting.is_none());
    }

    #[test]
    fn a_restart_closes_the_app_only_once_the_new_build_has_opened() {
        let mut running = Running::new(vec![on(&folder("restart-opens", &[]))]);
        let build = slow_build(&mut running);
        running.frame();
        running.app.restart(&running.screen.ctx.clone());
        running.until(|shots| shows(shots, ViewportId::ROOT, "Restarting…"));
        assert!(!running.closing.contains(&ViewportId::ROOT));
        build.send(Ok(())).unwrap();
        soon(|| {
            running.frame();
            running.closing.contains(&ViewportId::ROOT)
        });
        let State::Open(root) = &*work::lock(&running.app.slots[0].state) else { panic!() };
        assert!(root.restarting && root.quitting);
    }

    #[test]
    fn a_restart_that_ded_wait_refuses_brings_its_window_forward_and_is_offered_again() {
        let (first, root) =
            (folder("restart-held", &[]), folder("restart-held-by", &[("MSG", "message")]));
        let mut running = Running::new(vec![on(&first)]);
        running.app.arrived(waiting(&root.join("MSG")));
        let wait_viewport = running.app.slots[1].viewport;
        running.until(|shots| shows(shots, wait_viewport, "message"));
        click_restart(&mut running, "restart-wait_viewport-build");
        let refused = "Close this window of `ded --wait` before the restart";
        let mut commands = Vec::new();
        soon(|| {
            let shots = running.frame();
            let wait_shots = shots.iter().filter(|(id, ..)| *id == wait_viewport);
            commands.extend(wait_shots.flat_map(|(.., sent)| sent.clone()));
            shows(&shots, wait_viewport, refused)
        });
        assert!(commands.contains(&ViewportCommand::Minimized(false)), "{commands:?}");
        assert!(commands.contains(&ViewportCommand::Focus), "{commands:?}");
        running.until(|shots| shows(shots, ViewportId::ROOT, OFFER));
        assert_eq!(running.relaunches.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn a_window_that_cannot_write_its_backups_says_why_the_restart_failed() {
        let root = folder("restart-unsaved", &[("a.txt", "a\n"), ("blocked", "")]);
        let mut running = Running::new(vec![on(&root.join("a.txt"))]);
        running.until(|shots| shows(shots, ViewportId::ROOT, "a.txt"));
        soon(|| {
            running.frame();
            let State::Open(window) = &mut *work::lock(&running.app.slots[0].state) else {
                return false;
            };
            let path = window.tabs.active_path().cloned();
            let Some(mut text) = path.and_then(|path| window.tabs.text(&path)) else {
                return false;
            };
            crate::testing::retype(&mut text, "typed\n");
            // A file stands where the folder of the backups would be.
            window.extensions.backups = crate::features::backup::Backups::new(root.join("blocked"));
            true
        });
        running.app.restart(&running.screen.ctx.clone());
        assert_eq!(running.relaunches.load(Ordering::Relaxed), 0);
        running.until(|shots| shows(shots, ViewportId::ROOT, "Could not restart"));
    }

    /// Opens two windows with the focus in ROOT, and gives the viewport of the other.
    fn two_windows(name: &str) -> (Running, ViewportId) {
        let folders = ["first", "second"].map(|window| folder(&format!("{name}-{window}"), &[]));
        let mut running = Running::new(folders.iter().map(|f| on(f)).collect());
        running.focus = Some(ViewportId::ROOT);
        let other = running.app.slots[1].viewport;
        running.until(|shots| shots.iter().any(|(id, ..)| *id == other));
        (running, other)
    }

    /// Focuses each window in turn, and draws until only that window shows `text`.
    fn follows_the_focus(running: &mut Running, other: ViewportId, text: &str) {
        for (front, back) in
            [(ViewportId::ROOT, other), (other, ViewportId::ROOT), (ViewportId::ROOT, other)]
        {
            running.focus = Some(front);
            running.until(|shots| shows(shots, front, text) && !shows(shots, back, text));
        }
    }

    #[test]
    fn only_the_front_window_offers_the_restart() {
        let (mut running, other) = two_windows("offer-front");
        let exe = watch_build(&mut running, "offer-front-build");
        install(&exe, "new build");
        follows_the_focus(&mut running, other, OFFER);
    }

    #[test]
    fn only_the_front_window_shows_that_a_restart_waits() {
        let (mut running, other) = two_windows("restarting-front");
        let build = slow_build(&mut running);
        running.app.restart(&running.screen.ctx.clone());
        follows_the_focus(&mut running, other, "Restarting…");
        build.send(Err("The new build ended early".into())).unwrap();
        running.until(|shots| {
            shows(shots, ViewportId::ROOT, "Could not restart")
                && !shots.iter().any(|(_, shot, _)| shot.has("Restarting…"))
        });
        follows_the_focus(&mut running, other, "Could not restart");
    }

    #[test]
    fn a_failed_restart_and_its_new_offer_move_together() {
        let (mut running, other) = two_windows("failed-front");
        click_restart(&mut running, "failed-front-build");
        running.until(|shots| shows(shots, ViewportId::ROOT, "Could not restart"));
        running.focus = Some(other);
        running.until(|shots| {
            ["Could not restart", OFFER]
                .iter()
                .all(|text| shows(shots, other, text) && !shows(shots, ViewportId::ROOT, text))
        });
    }

    #[test]
    fn an_offer_closed_in_one_window_does_not_move_to_another() {
        let (mut running, other) = two_windows("offer-closed");
        let exe = watch_build(&mut running, "offer-closed-build");
        install(&exe, "new build");
        running.until(|shots| shows(shots, ViewportId::ROOT, OFFER));
        let shot = running.frame().remove(0).1;
        running.pressing.push((ViewportId::ROOT, shot.click(ui::icon::X)));
        running.until(|shots| !shows(shots, ViewportId::ROOT, OFFER));
        running.focus = Some(other);
        for _ in 0..5 {
            assert!(!running.frame().iter().any(|(_, shot, _)| shot.has(OFFER)));
        }
    }

    #[test]
    fn an_offer_moves_to_the_window_left_when_its_window_closes() {
        let (mut running, other) = two_windows("offer-left");
        let exe = watch_build(&mut running, "offer-left-build");
        install(&exe, "new build");
        running.focus = Some(other);
        running.until(|shots| shows(shots, other, OFFER));
        running.closing.push(other);
        running.until(|shots| shows(shots, ViewportId::ROOT, OFFER));
    }

    #[test]
    fn a_window_that_opens_after_a_new_build_offers_the_restart() {
        let mut running = Running::new(vec![on(&folder("offer-first", &[]))]);
        let exe = watch_build(&mut running, "offer-late-build");
        install(&exe, "new build");
        running.until(|shots| shows(shots, ViewportId::ROOT, OFFER));
        running.app.open_window(on(&folder("offer-late", &[])));
        let late = running.app.slots[1].viewport;
        running.until(|shots| shows(shots, late, OFFER));
    }

    #[test]
    fn a_restart_hands_over_the_windows_from_the_back_to_the_front_at_their_places() {
        let (first, second) = (folder("restart-back", &[]), folder("restart-front", &[]));
        let mut running = Running::new(vec![on(&first), on(&second)]);
        let other = running.app.slots[1].viewport;
        running.until(|shots| shots.iter().any(|(id, ..)| *id == other));
        running.frame();
        for (slot, raised) in running.app.slots.iter().zip([2, 1]) {
            if let State::Open(root) = &mut *work::lock(&slot.state) {
                root.raised = raised;
            }
        }
        let ctx = running.screen.ctx.clone();
        running.app.restart(&ctx);
        running.until(|shots| shots.iter().any(|(_, shot, _)| shot.has("Could not restart")));
        let new_build = work::lock(&running.new_build).clone();
        let placed = |w: &NewWindow| (w.target.clone(), w.at, w.size);
        assert_eq!(
            new_build.iter().map(placed).collect::<Vec<_>>(),
            [
                (Some(second), Some([40, 30]), Some([1280, 840])),
                (Some(first), Some([0, 0]), Some([1280, 840])),
            ]
        );
    }

    #[test]
    fn a_window_that_closes_leaves_the_app_and_the_directory() {
        let (first, second) = (
            folder("close-first", &[("first.txt", "")]),
            folder("close-second", &[("second.txt", "")]),
        );
        let mut running = Running::new(vec![on(&first), on(&second)]);
        let (other, id) = (running.app.slots[1].viewport, running.app.slots[1].id);
        running.until(|shots| shows(shots, other, "second.txt"));
        running.closing.push(other);
        running.frame();
        running.frame();
        assert_eq!(running.app.slots.len(), 1);
        assert!(!directory::is_open(id));
    }

    #[test]
    fn closing_the_window_in_root_moves_another_window_into_root() {
        let (first, second) = (
            folder("promote-first", &[("first.txt", "")]),
            folder("promote-second", &[("second.txt", "")]),
        );
        let mut running = Running::new(vec![on(&first), on(&second)]);
        let (other, id) = (running.app.slots[1].viewport, running.app.slots[1].id);
        running.until(|shots| shows(shots, other, "second.txt"));
        running.closing.push(ViewportId::ROOT);
        let shots = running.frame();
        let (_, _, commands) = &shots[0];
        assert!(commands.contains(&ViewportCommand::CancelClose), "{commands:?}");
        assert!(
            commands.iter().any(|c| matches!(c, ViewportCommand::OuterPosition(_))),
            "{commands:?}"
        );
        assert_eq!((running.app.slots.len(), running.app.slots[0].id), (1, id));
        running.until(|shots| shows(shots, ViewportId::ROOT, "second.txt"));
    }

    #[test]
    fn a_run_of_ded_shows_a_path_in_the_window_that_has_it_and_opens_the_rest_in_a_new_window() {
        let (first, other) =
            (folder("route-first", &[("a.txt", "a")]), folder("route-other", &[("b.txt", "b")]));
        let mut running = Running::new(vec![on(&first)]);
        running.until(|shots| shows(shots, ViewportId::ROOT, "a.txt"));
        let paths = vec![first.join("a.txt"), other.clone()];
        running.app.arrived(Incoming::Open { paths, marks: String::new(), here: None });
        assert_eq!(running.app.slots.len(), 2, "the folder that no window has opens a window");
        let opened = running.app.slots[1].viewport;
        running.until(|shots| shows(shots, opened, "b.txt"));
        let first_window = running.app.slots[0].state.clone();
        running.until(|_| match &*work::lock(&first_window) {
            State::Open(root) => {
                root.window.tabs.contains(&crate::workspace::FilePath::from(&*first.join("a.txt")))
            }
            _ => false,
        });
    }

    #[test]
    fn a_window_showing_paths_targets_the_first_folder_or_else_the_first_file() {
        let folder = crate::testing::folder("showing", &[("a.txt", ""), ("b.txt", "")]);
        let (a, b) = (folder.join("a.txt"), folder.join("b.txt"));
        let window = NewWindow::showing(vec![a.clone(), folder.clone(), b.clone()]);
        assert_eq!((window.target, window.open), (Some(folder), vec![a.clone(), b.clone()]));
        let window = NewWindow::showing(vec![a.clone(), b.clone()]);
        assert_eq!((window.target, window.open), (Some(a), vec![b]));
        assert_eq!(NewWindow::showing(Vec::new()), NewWindow::default());
    }

    #[test]
    fn a_window_requested_by_another_window_opens_on_the_next_frame() {
        let first = folder("requested-first", &[]);
        let second = folder("requested-second", &[("c.txt", "")]);
        let mut running = Running::new(vec![on(&first)]);
        running.frame();
        let id = request_window(&[second], &[]).unwrap();
        running.frame();
        let slot = running.app.slots.iter().find(|slot| slot.id == id).expect("the window opens");
        let viewport = slot.viewport;
        running.until(|shots| shows(shots, viewport, "c.txt"));
    }

    /// A window on `folder` with a tab of `name` that has unsaved changes.
    fn unsaved(folder: &std::path::Path, name: &str) -> NewWindow {
        NewWindow {
            target: Some(folder.to_path_buf()),
            open: vec![folder.join(name)],
            ..NewWindow::default()
        }
    }

    fn retyped(running: &mut Running, slot: usize, name: &str) {
        let state = Arc::clone(&running.app.slots[slot].state);
        running.until(|_| match &mut *work::lock(&state) {
            State::Open(root) => {
                let path = root.at(name);
                let Some(mut text) = root.window.tabs.text(&path) else { return false };
                crate::testing::retype(&mut text, "changed\n");
                true
            }
            _ => false,
        });
    }

    #[test]
    fn quit_closes_the_newest_window_first_and_the_window_in_root_last() {
        let (first, second) =
            (folder("quit-first", &[("a.txt", "a")]), folder("quit-second", &[("b.txt", "b")]));
        let mut running = Running::new(vec![on(&first), on(&second)]);
        let other = running.app.slots[1].viewport;
        running.until(|shots| shows(shots, other, "b.txt"));
        crate::window::bar::QUIT_ALL.store(true, Ordering::Release);
        soon(|| {
            running.frame();
            let others = running.app.slots.len() > 1;
            assert!(!(others && running.closing.contains(&ViewportId::ROOT)), "ROOT closed first");
            !others
        });
        assert!(running.app.quitting.is_some(), "the quit goes on to the window in ROOT");
        let root = Arc::clone(&running.app.slots[0].state);
        running.until(|_| matches!(&*work::lock(&root), State::Open(root) if root.closes));
    }

    #[cfg(unix)]
    #[test]
    fn a_quit_goes_on_to_the_next_window_after_a_command_is_stopped() {
        let folders = ["quit-shell-a", "quit-shell-b"].map(|name| folder(name, &[]));
        let mut running = Running::new(folders.iter().map(|f| on(f)).collect());
        let viewport = running.app.slots[1].viewport;
        running.until(|shots| shots.iter().any(|(shown, ..)| *shown == viewport));
        running.frame();
        let state = Arc::clone(&running.app.slots[1].state);
        let commands = || match &*work::lock(&state) {
            State::Open(root) => root.extensions.terminals.commands_running().len(),
            _ => 0,
        };
        if let State::Open(root) = &mut *work::lock(&state) {
            let ctx = running.screen.ctx.clone();
            let shown = crate::window::On::Shown;
            root.run_command(&ctx, crate::window::Command::NewTerminal, shown);
        }
        running.frame();
        running.pressing.push((viewport, vec![egui::Event::Paste("sleep 30\r".into())]));
        running.until(|_| commands() == 1);
        crate::window::bar::QUIT_ALL.store(true, Ordering::Release);
        running.until(|shots| shows(shots, viewport, "Terminate"));
        let shots = running.frame();
        let shot = &shots.iter().find(|(id, ..)| *id == viewport).unwrap().1;
        running.pressing.push((viewport, shot.click("Terminate")));
        soon(|| {
            running.frame();
            running.app.slots.len() == 1
        });
        assert!(running.app.quitting.is_some(), "the quit goes on to the window in ROOT");
    }

    #[test]
    fn the_windows_of_a_quit_close_in_one_batch() {
        let folders = ["batch-a", "batch-b", "batch-c"].map(|name| folder(name, &[("a.txt", "")]));
        let mut running = Running::new(folders.iter().map(|f| on(f)).collect());
        running.until(|shots| shots.len() == 3);
        let states: Vec<_> = running.app.slots.iter().map(|s| Arc::clone(&s.state)).collect();
        crate::window::bar::QUIT_ALL.store(true, Ordering::Release);
        soon(|| {
            running.frame();
            running.app.slots.len() == 1
        });
        running.app.exit();
        let batches: Vec<Option<u64>> = (states.iter())
            .map(|state| match &*work::lock(state) {
                State::Open(root) | State::Closed(root) => root.quit_batch,
                State::Waiting(_) => None,
            })
            .collect();
        assert!(batches[0].is_some());
        assert!(batches.iter().all(|batch| *batch == batches[0]), "{batches:?}");
    }

    #[test]
    fn a_cancel_of_the_question_about_unsaved_files_stops_the_quit() {
        let (first, second) =
            (folder("cancel-first", &[("a.txt", "a")]), folder("cancel-second", &[("b.txt", "b")]));
        let mut running = Running::new(vec![on(&first), unsaved(&second, "b.txt")]);
        let other = running.app.slots[1].viewport;
        retyped(&mut running, 1, "b.txt");
        // The new window's own focus of its first frames is over before the Quit.
        while matches!(&*work::lock(&running.app.slots[1].state), State::Open(root) if root.focus_frames > 0)
        {
            running.frame();
        }
        crate::window::bar::QUIT_ALL.store(true, Ordering::Release);
        let (mut question, mut focused) = (None, false);
        soon(|| {
            let shots = running.frame();
            let is_other =
                |(id, ..): &&(ViewportId, Screenshot, Vec<ViewportCommand>)| *id == other;
            focused |=
                shots.iter().filter(is_other).any(|(.., c)| c.contains(&ViewportCommand::Focus));
            question = shots.into_iter().find(|(id, shot, _)| *id == other && shot.has("Cancel"));
            question.is_some()
        });
        assert!(focused, "the window that asks comes to the front");
        assert!(!running.closing.contains(&ViewportId::ROOT));
        let (_, shot, _) = question.unwrap();
        running.pressing.push((other, shot.click("Cancel")));
        soon(|| {
            running.frame();
            running.app.quitting.is_none()
        });
        for _ in 0..3 {
            running.frame();
        }
        assert_eq!(running.app.slots.len(), 2, "both windows stay open");
        assert!(!running.closing.contains(&ViewportId::ROOT));
    }

    #[test]
    fn a_run_of_ded_on_a_file_goes_to_the_window_that_opened_the_file_alone() {
        let loose = folder("loose-file", &[("notes.txt", "notes")]).join("notes.txt");
        let mut running = Running::new(vec![on(&loose)]);
        let id = running.app.slots[0].id;
        assert_eq!(directory::nearest(&loose, None), Some(id), "a window is found before it draws");
        running.until(|shots| shows(shots, ViewportId::ROOT, "notes"));
        running.app.arrived(Incoming::Open {
            paths: vec![loose.clone()],
            marks: String::new(),
            here: None,
        });
        assert_eq!(running.app.slots.len(), 1, "the file does not open a second window");
    }

    #[test]
    fn a_run_of_ded_on_a_sibling_file_goes_to_the_window_that_serves_its_project() {
        let files = [
            ("Cargo.toml", "[package]\nname = \"p\"\n"),
            ("src/a.rs", "fn a() {}\n"),
            ("src/b.rs", "fn b() {}\n"),
        ];
        let project = folder("project-sibling", &files);
        let mut running = Running::new(vec![on(&project.join("src/a.rs"))]);
        let id = running.app.slots[0].id;
        let sibling = project.join("src/b.rs");
        running.until(|_| directory::nearest(&sibling, None) == Some(id));
        running.app.arrived(Incoming::Open {
            paths: vec![sibling.clone()],
            marks: String::new(),
            here: None,
        });
        assert_eq!(
            running.app.slots.len(),
            1,
            "the sibling does not start a second window and server"
        );
    }

    fn waiting(path: &std::path::Path) -> Incoming {
        let sent = Sent { path: path.to_path_buf(), marks: String::new() };
        Incoming::Wait(sent, crate::system::instance::Waiter::unconnected(path.to_path_buf()))
    }

    #[test]
    fn a_run_of_ded_wait_opens_a_window_of_its_own_that_no_other_run_reaches() {
        let root = folder("wait-own", &[("COMMIT_EDITMSG", "message")]);
        let message = root.join("COMMIT_EDITMSG");
        let mut running = Running::new(vec![on(&root)]);
        running.until(|shots| shows(shots, ViewportId::ROOT, "COMMIT_EDITMSG"));
        running.app.arrived(waiting(&message));
        assert_eq!(
            running.app.slots.len(),
            2,
            "the wait opens a window although the first has the folder"
        );
        let (waited, viewport) = (running.app.slots[1].id, running.app.slots[1].viewport);
        running.until(|shots| shows(shots, viewport, "message"));
        assert_ne!(directory::nearest(&message, None), Some(waited));
        let state = Arc::clone(&running.app.slots[1].state);
        let root_window = match &*work::lock(&state) {
            State::Open(root) => {
                assert!(root.window.waiting && root.window.folders.is_empty());
                assert!(!root.runs(crate::window::Command::Open, crate::window::On::Shown));
                assert!(!root.runs(crate::window::Command::NewBuffer, crate::window::On::Shown));
                true
            }
            _ => false,
        };
        assert!(root_window);
    }

    #[test]
    fn the_editor_that_a_run_of_ded_wait_started_gives_the_run_its_window() {
        let root = folder("wait-started", &[("COMMIT_EDITMSG", "message")]);
        let message = root.join("COMMIT_EDITMSG");
        let window =
            NewWindow { target: Some(message.clone()), wait: true, ..NewWindow::default() };
        let mut running = Running::new(vec![window]);
        running.app.arrived(waiting(&message));
        assert_eq!(
            running.app.slots.len(),
            1,
            "the run claims the window that the editor started with"
        );
    }

    #[test]
    fn closing_the_tab_of_a_window_for_ded_wait_closes_the_window() {
        let (first, root) =
            (folder("wait-first", &[]), folder("wait-close", &[("MSG", "message")]));
        let message = root.join("MSG");
        let mut running = Running::new(vec![on(&first)]);
        running.app.arrived(waiting(&message));
        let viewport = running.app.slots[1].viewport;
        running.until(|shots| shows(shots, viewport, "message"));
        let state = Arc::clone(&running.app.slots[1].state);
        if let State::Open(root) = &mut *work::lock(&state) {
            let view = root.window.tabs.active().expect("the file shows");
            root.window.close_tab(view);
        }
        soon(|| {
            running.frame();
            running.app.slots.len() == 1
        });
    }

    #[test]
    fn a_quit_asks_each_window_with_unsaved_files_in_turn() {
        let (first, second) =
            (folder("turns-first", &[("a.txt", "a")]), folder("turns-second", &[("b.txt", "b")]));
        let mut running = Running::new(vec![unsaved(&first, "a.txt"), unsaved(&second, "b.txt")]);
        let other = running.app.slots[1].viewport;
        retyped(&mut running, 0, "a.txt");
        retyped(&mut running, 1, "b.txt");
        crate::window::bar::QUIT_ALL.store(true, Ordering::Release);
        let question_shot = |running: &mut Running, viewport: ViewportId| {
            let mut question = None;
            soon(|| {
                let shots = running.frame();
                question = shots
                    .into_iter()
                    .find(|(id, shot, _)| *id == viewport && shot.has("Don't Save"));
                question.is_some()
            });
            question.unwrap().1
        };
        let shot = question_shot(&mut running, other);
        running.pressing.push((other, shot.click("Don't Save")));
        let shot = question_shot(&mut running, ViewportId::ROOT);
        assert_eq!(running.app.slots.len(), 1, "the window that answered closed");
        running.pressing.push((ViewportId::ROOT, shot.click("Don't Save")));
        let root = Arc::clone(&running.app.slots[0].state);
        running.until(|_| matches!(&*work::lock(&root), State::Open(root) if root.closes));
    }

    /// Opens five windows with a tab of unsaved changes in each.
    fn five_unsaved(name: &str) -> Running {
        let folders: Vec<_> =
            (0..5).map(|k| folder(&format!("{name}-{k}"), &[("a.txt", "a")])).collect();
        let mut running = Running::new(folders.iter().map(|f| unsaved(f, "a.txt")).collect());
        (0..5).for_each(|k| retyped(&mut running, k, "a.txt"));
        running
    }

    /// Draws until a window asks once about the unsaved changes of every window, and gives the window and its shot.
    fn quit_all_question(running: &mut Running) -> (ViewportId, Screenshot) {
        let mut question = None;
        soon(|| {
            let shots = running.frame();
            let asks = |shot: &Screenshot| shot.has("Quit with unsaved changes in 5 windows?");
            question = shots.into_iter().find(|(_, shot, _)| asks(shot));
            question.is_some()
        });
        let (viewport, shot, _) = question.unwrap();
        (viewport, shot)
    }

    #[test]
    fn a_quit_of_many_windows_with_unsaved_changes_asks_once_and_can_discard_them_all() {
        let mut running = five_unsaved("once-discard");
        crate::window::bar::QUIT_ALL.store(true, Ordering::Release);
        let (viewport, shot) = quit_all_question(&mut running);
        running.pressing.push((viewport, shot.click("Discard Changes")));
        soon(|| {
            running.frame();
            running.app.slots.len() == 1
        });
        let root = Arc::clone(&running.app.slots[0].state);
        running.until(|_| matches!(&*work::lock(&root), State::Open(root) if root.closes));
    }

    #[test]
    fn a_cancel_of_the_quit_all_question_leaves_every_window_open() {
        let mut running = five_unsaved("once-cancel");
        crate::window::bar::QUIT_ALL.store(true, Ordering::Release);
        let (viewport, shot) = quit_all_question(&mut running);
        running.pressing.push((viewport, shot.click("Cancel")));
        soon(|| {
            running.frame();
            running.app.asking_once.is_none()
        });
        for _ in 0..3 {
            running.frame();
        }
        assert_eq!((running.app.slots.len(), running.app.quitting), (5, None));
    }

    #[test]
    fn a_quit_in_the_window_of_ded_wait_closes_that_window_alone() {
        let (first, root) =
            (folder("wait-quit-first", &[]), folder("wait-quit", &[("MSG", "message")]));
        let message = root.join("MSG");
        let mut running = Running::new(vec![on(&first)]);
        running.app.arrived(waiting(&message));
        let viewport = running.app.slots[1].viewport;
        running.until(|shots| shows(shots, viewport, "message"));
        assert_eq!(
            crate::window::bar::key_viewport(),
            viewport,
            "the window of the last pass has the keys"
        );
        crate::window::bar::QUIT_ALL.store(true, Ordering::Release);
        soon(|| {
            running.frame();
            running.app.slots.len() == 1
        });
        for _ in 0..3 {
            running.frame();
        }
        assert_eq!((running.app.slots.len(), running.app.quitting), (1, None));
        assert!(!running.closing.contains(&ViewportId::ROOT));
    }

    #[test]
    fn a_restart_waits_until_the_window_of_ded_wait_has_closed() {
        let (first, root) =
            (folder("restart-wait-first", &[]), folder("restart-wait", &[("MSG", "message")]));
        let mut running = Running::new(vec![on(&first)]);
        running.app.arrived(waiting(&root.join("MSG")));
        let viewport = running.app.slots[1].viewport;
        running.until(|shots| shows(shots, viewport, "message"));
        running.app.restart(&running.screen.ctx.clone());
        assert_eq!(
            running.relaunches.load(Ordering::Relaxed),
            0,
            "the restart did not start a new build"
        );
        assert_eq!(running.app.slots.len(), 2);
        let state = Arc::clone(&running.app.slots[1].state);
        let State::Open(root) = &*work::lock(&state) else { panic!("the window stays open") };
        assert!(!root.restarting);
        let view = root.window.tabs.active().expect("the file shows");
        assert!(!root.window.leaves(view), "the file of the wait does not move to another window");
    }

    #[test]
    fn a_window_that_closed_leaves_the_app_without_a_frame_of_root() {
        let (first, second) = (folder("bury-first", &[]), folder("bury-second", &[("b.txt", "")]));
        let mut running = Running::new(vec![on(&first), on(&second)]);
        let other = running.app.slots[1].viewport;
        running.until(|shots| shows(shots, other, "b.txt"));
        running.closing.push(other);
        running.frame();
        assert!(matches!(*work::lock(&running.app.slots[1].state), State::Closed(_)));
        running.app.requests(&running.screen.ctx.clone());
        assert_eq!(running.app.slots.len(), 1);
    }
}
