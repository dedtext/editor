//! A shell in a tab.
//!
//! A terminal's tab is shown while the pane draws the tab, and seen while the tab is shown in the window in front.
//! A bell, or a long command that ends, while the tab is not seen marks the tab's glyph until the tab is seen.

pub(crate) mod clean;
mod find;
mod fold;
mod input;
mod page;
mod pictures;
pub(crate) mod restore;
pub(crate) mod resume;
pub(crate) mod screen;
mod session;
#[cfg(test)]
mod tests;
mod wait;

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::focus::ViewId;
use crate::system::Limits;
use crate::system::preferences::published;
use crate::system::state::{ClosedTerminal, CommandExit, ResumeTerminal};
use crate::system::work;
use crate::window::{
    Choice, Choices, Command, Confirmation, Effect, Extension, Root, Tab, TabContent, Window,
};
use crate::workspace::FilePath;

use session::Session;
pub(crate) use session::{folder_name, from_home, login_shell};

/// The start of the path of a terminal's tab.
const PREFIX: &str = "\0\u{1}terminal/";

/// Whether the tab of `path` is a terminal's.
pub(crate) fn owns(path: &str) -> bool {
    path.starts_with(PREFIX)
}

/// The terminals of a window.
#[derive(Default)]
pub(crate) struct Terminals {
    sessions: BTreeMap<FilePath, Session>,
    /// The number of the next terminal's tab.
    next: u64,
    /// The window's key in `system::dock`, and the count that the window last reported.
    dock: Option<(egui::Id, usize)>,
    /// The files of the screens that a restart carries.
    carried: Vec<String>,
    /// The folder that the run of `ded` that opened the window ran in.
    pub(crate) here: Option<PathBuf>,
    /// When the closing window first told its commands to end.
    ending_since: Option<std::time::Instant>,
}

/// A terminal on its way to another window.
///
/// The windows share it until one of them takes the terminal, so that a move that fails can take the terminal back.
#[derive(Clone)]
pub(crate) struct MovingTerminal(Arc<Mutex<Option<Session>>>);

/// The event that a terminal's glyph marks until its tab is seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mark {
    Bell,
    Passed,
    Failed,
}

impl Mark {
    fn glyph(self) -> &'static str {
        match self {
            Mark::Bell => ui::icon::BELL_SIMPLE_FILL,
            Mark::Passed => ui::icon::CHECK_CIRCLE,
            Mark::Failed => ui::icon::X_CIRCLE,
        }
    }
}

impl From<Mark> for ui::band::TerminalMark {
    fn from(mark: Mark) -> Self {
        match mark {
            Mark::Bell => ui::band::TerminalMark::Bell,
            Mark::Passed => ui::band::TerminalMark::Passed,
            Mark::Failed => ui::band::TerminalMark::Failed,
        }
    }
}

impl Terminals {
    /// Counts the bytes of the pictures of every terminal.
    pub(crate) fn image_bytes(&self) -> usize {
        let screens = self.sessions.values().filter_map(|session| session.screen.as_ref());
        screens.map(screen::Screen::image_bytes).sum()
    }

    /// Forgets the oldest pictures until `bytes` are freed.
    ///
    /// The terminal that keeps the most bytes sheds first. Returns the bytes that it freed.
    pub(crate) fn shed_images(&mut self, bytes: usize) -> usize {
        let mut screens: Vec<&mut screen::Screen> =
            self.sessions.values_mut().filter_map(|session| session.screen.as_mut()).collect();
        screens.sort_by_key(|screen| std::cmp::Reverse(screen.image_bytes()));
        let mut freed = 0;
        for screen in screens {
            if freed >= bytes {
                break;
            }
            freed += screen.shed_images(bytes - freed);
        }
        freed
    }

    /// Opens a terminal in `folder` in the focused pane, and gives it the keys.
    pub(crate) fn open(&mut self, window: &mut Window, folder: PathBuf) {
        self.next += 1;
        let path = FilePath::from(format!("{PREFIX}{}", self.next));
        let session = Session::new(folder, &published().terminal);
        self.sessions.insert(path.clone(), session);
        let tab = Tab::new(path.clone(), None, TabContent::Page);
        let view = tab.id();
        window.tabs.add(tab);
        window.tabs.show(&path);
        window.focus.move_to(Some(view));
    }

    /// Removes a terminal from the window without stopping its shell.
    pub(crate) fn send(&mut self, path: &str) -> Option<MovingTerminal> {
        let session = self.sessions.remove(path)?;
        Some(MovingTerminal(Arc::new(Mutex::new(Some(session)))))
    }

    /// Shows the terminal `moving` in a new tab of `pane`, and gives it the keys.
    ///
    /// Returns false where another window has taken the terminal.
    pub(crate) fn receive(
        &mut self,
        window: &mut Window,
        pane: usize,
        moving: &MovingTerminal,
    ) -> bool {
        let Some(mut session) = work::lock(&moving.0).take() else { return false };
        session.enter(&window.ctx);
        self.next += 1;
        let path = FilePath::from(format!("{PREFIX}{}", self.next));
        self.sessions.insert(path.clone(), session);
        let tab = Tab::new(path, None, TabContent::Page);
        let view = tab.id();
        let pane = pane.min(window.tabs.panes().len() - 1);
        window.tabs.push_to(pane, tab);
        window.tabs.focus(pane);
        window.focus.move_to(Some(view));
        true
    }

    /// Picks the folder that a new terminal starts in.
    ///
    /// The active terminal's folder comes first, then the window's folder of the active file. A file outside the
    /// window's folders gives its own folder. Then come the first folder, the folder that `ded` ran in and home.
    pub(crate) fn folder_for(window: &Window, terminals: &Terminals) -> PathBuf {
        let active = window.tabs.active_path().cloned().unwrap_or_default();
        if let Some(session) = terminals.sessions.get(&active) {
            return session.folder_now().to_path_buf();
        }
        let file = crate::workspace::paths::on_disk(&active).then(|| active.as_path());
        let root = |file: &Path| {
            let roots = window.folders.iter().filter(|folder| file.starts_with(folder));
            roots.max_by_key(|folder| folder.components().count()).cloned()
        };
        (file.and_then(|file| root(file).or_else(|| file.parent().map(Path::to_path_buf))))
            .or_else(|| window.folders.first().cloned())
            .or_else(|| terminals.here.clone())
            .unwrap_or_else(session::home)
    }

    /// Lists the window's terminals in tab order with the output that the closed window saves.
    ///
    /// Each output is empty unless `output` is set.
    pub(crate) fn keep(&self, window: &Window, output: bool) -> (Vec<ClosedTerminal>, Vec<String>) {
        let active = window.tabs.active();
        let sessions =
            window.tabs.iter().filter_map(|tab| Some((tab.id(), self.sessions.get(tab.path())?)));
        sessions
            .map(|(view, session)| {
                let title = restore::hidden(&session.title());
                let closed = ClosedTerminal {
                    folder: session.folder_now().to_path_buf(),
                    title,
                    shell: session.shell.clone(),
                    shown: active == Some(view),
                    output: None,
                };
                let screen = session.screen.as_ref().filter(|_| output);
                let output = screen.and_then(restore::keep);
                (closed, output.unwrap_or_default())
            })
            .unzip()
    }

    /// Brings back the terminals of a closed window as shells that are not running.
    ///
    /// The terminal that had the focus takes it again.
    fn restore(&mut self, window: &mut Window, closed: Vec<ClosedTerminal>) {
        let mut active = window.tabs.active();
        let choices = published().terminal.clone();
        for closed in closed {
            self.next += 1;
            let path = FilePath::from(format!("{PREFIX}{}", self.next));
            let mut session = Session::new(closed.folder, &choices);
            session.shell = closed.shell;
            session.last_title = Some(closed.title);
            let output = closed.output.as_deref().map(restore::read).unwrap_or_default();
            session.restored =
                Some(format!("{}{}", restore::marker(output.saved), output.text).into_bytes());
            self.sessions.insert(path.clone(), session);
            let tab = Tab::new(path, None, TabContent::Page);
            if closed.shown {
                active = Some(tab.id());
                window.focus.move_to(active);
            }
            window.tabs.push(tab);
        }
        if let Some(active) = active {
            window.tabs.show_view(active);
        }
    }

    /// Carries the window's terminals in tab order to the new build of a restart.
    ///
    /// This editor stops reading each running shell, and the new build reads it instead.
    pub(crate) fn carry(
        &mut self,
        window: &Window,
        limit: std::time::Duration,
    ) -> Vec<ResumeTerminal> {
        let shown = window.tabs.active_path().cloned();
        let paths =
            window.tabs.iter().map(Tab::path).filter(|path| self.sessions.contains_key(*path));
        let paths: Vec<FilePath> = paths.cloned().collect();
        // Every reader stops at its next poll, so they are all told before any is waited on.
        self.sessions.values().for_each(Session::stop_reading);
        let mut terminals = Vec::new();
        for path in paths {
            let Some(session) = self.sessions.get_mut(&path) else { continue };
            let (snapshot, live) = session.carry(limit);
            let shown = shown.as_ref() == Some(&path);
            // A bell in the last output that the old build read marks the tab as it would have on the next frame.
            let rang = session.screen.as_mut().is_some_and(|screen| screen.take_bell());
            let ended = session.take_outcome(window.shared.limits.interactive).filter(|_| !shown);
            let screen = resume::write(&snapshot);
            self.carried.extend(screen.clone());
            terminals.push(ResumeTerminal {
                folder: session.folder_now().to_path_buf(),
                shell: session.shell.clone(),
                name: session.name.clone(),
                title: live.is_none().then(|| session.title()),
                live,
                screen,
                shown,
                bell: session.bell || (rang && !shown),
                outcome: ended.or(session.outcome).map(|status| CommandExit { status }),
            });
        }
        terminals
    }

    /// Reads the shells of a failed restart again, and removes the files of their screens.
    pub(crate) fn stay(&mut self, ctx: &egui::Context) {
        #[cfg(unix)]
        self.sessions.values_mut().for_each(|session| session.stay(ctx));
        #[cfg(not(unix))]
        let _ = ctx;
        resume::discard(std::mem::take(&mut self.carried));
    }

    /// Wakes the window of `waker` with the output of each shell from now on.
    pub(crate) fn wake_for(&self, waker: &work::Waker) {
        self.sessions.values().for_each(|session| session.wake_for(waker));
    }

    /// Shows the terminals that a restart carried, and reads again each shell that still runs.
    fn resume(&mut self, window: &mut Window, terminals: Vec<ResumeTerminal>) {
        let mut shown = window.tabs.active_path().cloned();
        let mut focus = None;
        let choices = published().terminal.clone();
        for terminal in terminals {
            self.next += 1;
            let path = FilePath::from(format!("{PREFIX}{}", self.next));
            let mut session = Session::new(terminal.folder, &choices);
            (session.shell, session.name) = (terminal.shell, terminal.name);
            session.bell = terminal.bell;
            session.outcome = terminal.outcome.map(|outcome| outcome.status);
            let snapshot = terminal.screen.as_deref().map(resume::read).unwrap_or_default();
            #[cfg(unix)]
            let snapshot =
                match terminal.live.and_then(|live| Some((resume::pty(live.pty)?, live.pid))) {
                    Some(master) => {
                        session.reattach(&window.ctx, master, snapshot, &choices);
                        None
                    }
                    None => Some(snapshot),
                };
            #[cfg(not(unix))]
            let snapshot = Some(snapshot);
            // A shell that never started starts in the new build as a new one does.
            if let Some(snapshot) = snapshot.filter(|snapshot| !snapshot.text.is_empty()) {
                session.last_title = terminal.title;
                session.restored = Some(snapshot.text.into_bytes());
            }
            self.sessions.insert(path.clone(), session);
            let tab = Tab::new(path.clone(), None, TabContent::Page);
            if terminal.shown {
                (shown, focus) = (Some(path), Some(tab.id()));
            }
            window.tabs.push(tab);
        }
        if let Some(shown) = shown {
            window.tabs.show(&shown);
        }
        if focus.is_some() {
            window.focus.move_to(focus);
        }
    }

    /// Titles the tab of `path` without the symbol that leads the title.
    pub(crate) fn title(&self, path: &str) -> String {
        let Some(session) = self.sessions.get(path) else {
            return "Terminal".into();
        };
        without_pictograph(session.title())
    }

    /// Titles the sidebar's row of `path` without the symbol that leads the title.
    pub(crate) fn row_title(&self, path: &str) -> String {
        self.sessions
            .get(path)
            .map_or_else(|| "Terminal".into(), |s| without_pictograph(s.row_title()))
    }

    /// Shortens the shell's folder to the name that the row of `path` shows.
    pub(crate) fn row_folder(&self, path: &str) -> String {
        self.folder_of(path).map(folder_name).unwrap_or_default()
    }

    /// Picks the glyph of the tab of `path` and its mark.
    ///
    /// A mark's glyph wins over the symbol that leads the title, such as an app's spinner, and that symbol wins over
    /// the spinner of a busy command. A command that only waits, or that runs longer than `limits.unresponsive`, shows
    /// an hourglass instead.
    pub(crate) fn glyph(&self, path: &str, limits: &Limits) -> (Cow<'static, str>, Option<Mark>) {
        let Some(session) = self.sessions.get(path) else {
            return (ui::icon::TERMINAL_WINDOW.into(), None);
        };
        let mark = match (session.bell, session.outcome) {
            (true, _) => Some(Mark::Bell),
            (false, Some(Some(0) | None)) => Some(Mark::Passed),
            (false, Some(Some(_))) => Some(Mark::Failed),
            (false, None) => None,
        };
        let glyph = match mark {
            Some(mark) => mark.glyph().into(),
            None => match pictograph(&session.title()) {
                Some((symbol, _)) => symbol.to_owned().into(),
                None if session.busy(limits.quiet)
                    && (session.waits() || session.ran_long(limits.unresponsive)) =>
                {
                    ui::icon::HOURGLASS.into()
                }
                None if session.busy(limits.quiet) => ui::icon::CIRCLE_NOTCH.into(),
                None => ui::icon::TERMINAL_WINDOW.into(),
            },
        };
        (glyph, mark)
    }

    /// Whether a pane shows the terminal of `view`, and else how far its glyph turns to accent after the symbol
    /// that leads its title turns.
    pub(crate) fn showing(
        &self,
        window: &Window,
        (view, path): (ViewId, &str),
    ) -> ui::band::Showing {
        if window.tabs.shows(view) {
            return ui::band::Showing::InPane;
        }
        let turned = self.sessions.get(path).and_then(|session| session.symbol_turned);
        ui::band::Showing::Hidden { heat: turned.map_or(0.0, |at| heat(at.elapsed())) }
    }

    /// Renames the terminal of `path`.
    ///
    /// A blank `name` gives back the title that the app or the shell sets.
    pub(crate) fn rename(&mut self, path: &str, name: &str) {
        if let Some(session) = self.sessions.get_mut(path) {
            let name = name.trim();
            session.name = (!name.is_empty()).then(|| name.to_string());
        }
    }

    /// Whether the shell of `path` has stopped, or never ran because the tab was restored.
    pub(crate) fn exited(&self, path: &str) -> bool {
        self.sessions
            .get(path)
            .is_some_and(|session| session.screen.is_some() && !session.running())
    }

    /// The command that runs in the terminal of `path`.
    pub(crate) fn command_running(&self, path: &str) -> Option<String> {
        self.sessions.get(path)?.command_running()
    }

    /// The commands that run in every terminal.
    pub(crate) fn commands_running(&self) -> Vec<String> {
        self.sessions.values().filter_map(Session::command_running).collect()
    }

    /// Whether the closing window waits for a command after it tells every one to end.
    ///
    /// The wait lets the saved output include what each command prints as it ends. It lasts `limits.save` at most.
    pub(crate) fn end_commands(&mut self, limits: &crate::system::Limits) -> bool {
        let since = *self.ending_since.get_or_insert_with(std::time::Instant::now);
        let mut waits = false;
        for session in self.sessions.values_mut() {
            waits |= session.end_command(limits.refresh);
        }
        waits && since.elapsed() < limits.save
    }

    /// Ends the command of every terminal and reads what each prints, for a window that closes without another frame.
    pub(crate) fn finish(&mut self, window: &Window) {
        let limits = window.shared.limits;
        while self.end_commands(&limits) {
            std::thread::sleep(Duration::from_millis(5));
            for session in self.sessions.values_mut() {
                session.read(&window.ctx, &limits);
            }
        }
    }

    /// The folder and the shell of the terminal of `path`, for the status line.
    pub(crate) fn about(&self, path: &str) -> Option<(&Path, String)> {
        let session = self.sessions.get(path)?;
        Some((session.folder_now(), session.shell_name()))
    }

    /// Finds which shell runs in the terminal at `path`.
    pub(crate) fn shell_of(&self, path: &str) -> Option<&Path> {
        Some(&self.sessions.get(path)?.shell)
    }

    /// The folder that the shell of `path` is in.
    pub(crate) fn folder_of(&self, path: &str) -> Option<&Path> {
        Some(self.sessions.get(path)?.folder_now())
    }

    /// Whether a terminal's grid has the keys.
    pub(crate) fn has_keys(&self, window: &Window, ctx: &egui::Context) -> bool {
        let focused = ctx.memory(|m| m.focused());
        focused.is_some_and(|id| self.sessions.keys().any(|path| page::grid_id(window, path) == id))
    }

    /// Starts the shell of the preferences in the terminal of `view`, in the folder that the last shell was in.
    pub(crate) fn restart(&mut self, window: &mut Window, view: ViewId) {
        let Some(path) = window.tabs.path(view).cloned() else { return };
        let Some(session) = self.sessions.get_mut(&path) else { return };
        session.folder = session.folder_now().to_path_buf();
        session.shell = session::shell(window.shared.settings.shell());
        if let Some(mut pty) = session.pty.take() {
            pty.stop();
        }
        // The next frame of the page starts the shell, at the size of its pane.
        session.exited = None;
        session.failed = None;
        session.size = Default::default();
        window.focus.move_to(Some(view));
        window.ctx.request_repaint();
    }

    /// Clears the screen and the scrollback of the terminal of `view`.
    pub(crate) fn clear(&mut self, window: &Window, view: ViewId) {
        let Some(session) = window.tabs.path(view).and_then(|path| self.sessions.get_mut(path))
        else {
            return;
        };
        if let Some(screen) = &mut session.screen {
            // The screen is erased and the cursor goes home, and the shell is asked to draw its prompt again.
            screen.feed(b"\x1b[H\x1b[2J\x1b[3J");
            session.scroll = 0;
            session.selection = None;
            if let Some(pty) = session.pty.as_ref().filter(|_| !screen.alternate()) {
                pty.write(b"\x0c".to_vec());
            }
        }
    }

    /// Reads the scrollback and the screen of the terminal of `path` as one line for each row.
    #[cfg(all(test, unix))]
    pub(crate) fn text(&self, path: &str) -> String {
        let Some(screen) = self.sessions.get(path).and_then(|session| session.screen.as_ref())
        else {
            return String::new();
        };
        let (_, rows) = screen.size();
        let rows = screen.rows(0, screen.history() + rows);
        let line = |row: &ui::terminal::Row| row.cells.iter().map(|c| c.ch).collect::<String>();
        rows.iter().map(|row| line(row).trim_end().to_string()).collect::<Vec<_>>().join("\n")
    }

    /// Counts the terminals that rang at the last report to the Dock.
    #[cfg(all(test, unix))]
    pub(crate) fn ringing(&self) -> usize {
        self.dock.map_or(0, |(_, ringing)| ringing)
    }

    /// Whether `view` is a terminal's tab.
    pub(crate) fn is_terminal(&self, window: &Window, view: ViewId) -> bool {
        window.tabs.path(view).is_some_and(|path| self.sessions.contains_key(path))
    }

    /// Draws the terminal of `view`.
    ///
    /// A right click offers the groups of `menu` after the terminal's own rows.
    pub(crate) fn page(
        &mut self,
        ui: &mut egui::Ui,
        window: &mut Window,
        view: ViewId,
        menu: &[Vec<(Command, (&'static str, String))>],
    ) -> Vec<Effect> {
        let path = window.tabs.path(view).cloned().unwrap_or_default();
        match self.sessions.get_mut(&path) {
            Some(session) => page::draw(ui, window, (view, &path), session, menu),
            None => {
                ui.centered_and_justified(|ui| ui::hint(ui, "This terminal has closed"));
                Vec::new()
            }
        }
    }
}

/// The prompt that asks before closing or restarting a terminal stops the command that runs in it.
#[derive(PartialEq)]
pub(crate) enum Stopping {
    Close(ViewId),
    Restart(ViewId),
}

impl Root {
    /// Closes the tab of `view` after a question while a command runs or a file has unsaved changes.
    pub(crate) fn ask_close_tab(&mut self, view: ViewId) {
        match self
            .extensions
            .terminals
            .command_running(self.window.tabs.path(view).map_or("", FilePath::as_str))
        {
            Some(command) => ask_stop(&mut self.window, &command, Stopping::Close(view)),
            None => self.window.ask_close(view),
        }
    }

    /// Restarts the terminal of `view`, first asking where a command runs in it.
    pub(crate) fn ask_restart_terminal(&mut self, view: ViewId) {
        match self
            .extensions
            .terminals
            .command_running(self.window.tabs.path(view).map_or("", FilePath::as_str))
        {
            Some(command) => ask_stop(&mut self.window, &command, Stopping::Restart(view)),
            None => self.extensions.terminals.restart(&mut self.window, view),
        }
    }
}

fn ask_stop(window: &mut Window, command: &str, stopping: Stopping) {
    let (verb, detail, action) = match stopping {
        Stopping::Close(_) => ("Terminate", "Closing the tab stops the command.", "Terminate"),
        Stopping::Restart(_) => ("Stop", "Restarting stops the command.", "Stop and Restart"),
    };
    let title = format!("{verb} `{command}`?");
    window.modal.confirm(Confirmation::new(
        stopping,
        title,
        detail,
        Choices::Confirm(action.into()),
    ));
}

impl Extension for Terminals {
    /// Lets go of the terminals whose tabs closed, and reads what each shell printed.
    fn reconcile(&mut self, window: &mut Window) {
        if let Some(terminals) = resume::take(window.id) {
            self.resume(window, terminals);
        }
        if let Some(closed) = restore::take(window.id) {
            self.restore(window, closed);
        }
        match window.modal.take::<Stopping>() {
            Some((Stopping::Close(view), reply)) if reply.choice == Choice::Action => {
                window.close_tab(view);
            }
            Some((Stopping::Restart(view), reply)) if reply.choice == Choice::Action => {
                self.restart(window, view);
            }
            _ => {}
        }
        self.sessions.retain(|path, _| window.tabs.contains(path));
        // The tab's folder follows the shell, so that the status line shows the branch of where the shell is.
        for tab in window.tabs.iter_mut() {
            let Some(session) = self.sessions.get(tab.path()) else { continue };
            let folder = session.folder_now();
            if Path::new(&tab.folder) != folder {
                tab.folder = FilePath::from(folder).to_string();
            }
        }
        let limits = window.shared.limits;
        let active: Vec<FilePath> = (window.tabs.panes().iter())
            .filter_map(|pane| pane.active_tab().map(|tab| tab.path().clone()))
            .collect();
        let mut more = false;
        let in_front = window.ctx.input(|i| i.focused);
        let keys = window.ctx.memory(|m| m.focused());
        let mut rang = false;
        for (path, session) in &mut self.sessions {
            let changed = session.read(&window.ctx, &limits);
            session.note_running(&window.ctx, &limits);
            note_symbol(session);
            if let Some(after) = session.symbol_turned.and_then(|at| cooling(at.elapsed(), &limits))
            {
                window.ctx.request_repaint_after(after);
            }
            more |= !session.pending.is_empty();
            let visible = active.contains(path);
            // The app hears that it lost the keys when another pane takes them, its tab stops showing or its window
            // goes behind another.
            let has_keys = keys == Some(page::grid_id(window, path));
            session.report_focus(in_front && visible && has_keys);
            let outcome = session.take_outcome(limits.interactive);
            let Some(screen) = &mut session.screen else { continue };
            if let Some(text) = screen.take_copy() {
                window.ctx.copy_text(text);
            }
            let bell = screen.take_bell();
            if bell && !(visible && in_front) {
                rang |= !session.bell;
                session.bell = true;
            }
            if !visible {
                session.outcome = outcome.or(session.outcome);
            }
            if changed && visible {
                window.ctx.request_repaint();
            }
            if let Some(at) = screen.release(limits.refresh) {
                window
                    .ctx
                    .request_repaint_after(at.saturating_duration_since(std::time::Instant::now()));
            }
        }
        if more {
            window.ctx.request_repaint();
        }
        let ringing = self.sessions.values().filter(|session| session.bell).count();
        let key = window.id.of("dock");
        if rang || self.dock.is_none_or(|(_, reported)| reported != ringing) {
            crate::system::dock::attend(key, ringing, rang);
            self.dock = Some((key, ringing));
        }
    }

    fn exit(&mut self) {
        if let Some((key, _)) = self.dock.take() {
            crate::system::dock::attend(key, 0, false);
        }
        for session in self.sessions.values_mut() {
            if let Some(mut pty) = session.pty.take() {
                pty.stop();
            }
        }
    }
}

/// The time that a turned symbol stays in accent.
const HOT: Duration = Duration::from_secs(5);
/// The time that a symbol then takes to fade back to its own color.
const FADE: Duration = Duration::from_secs(5);

/// Notes when the symbol that leads the title of `session` turns into another.
///
/// A symbol that appears where there was none has not turned, so a title that keeps one symbol stays muted.
fn note_symbol(session: &mut Session) {
    let symbol = pictograph(&session.title()).map(|(symbol, _)| symbol.to_owned());
    if symbol == session.symbol {
        return;
    }
    session.symbol_turned = match (&session.symbol, &symbol) {
        (Some(_), Some(_)) => Some(Instant::now()),
        _ => None,
    };
    session.symbol = symbol;
}

/// How far a glyph is turned to accent `elapsed` after its symbol turned.
fn heat(elapsed: Duration) -> f32 {
    let fading = elapsed.saturating_sub(HOT);
    1.0 - (fading.as_secs_f32() / FADE.as_secs_f32()).min(1.0)
}

/// The time until the next frame should draw a glyph that turned `elapsed` ago, while it still fades.
fn cooling(elapsed: Duration, limits: &Limits) -> Option<Duration> {
    match elapsed {
        _ if elapsed < HOT => Some(HOT - elapsed),
        _ if elapsed < HOT + FADE => Some(limits.frame * 4),
        _ => None,
    }
}

/// Splits a title that leads with one symbol and a space, such as `◐ build`, into the symbol and the rest.
///
/// A symbol is a character from the blocks of arrows through dingbats and braille to the emoji planes. An emoji
/// presentation selector after it is dropped, and a title of only the symbol is not split.
fn without_pictograph(title: String) -> String {
    match pictograph(&title) {
        Some((_, rest)) => rest.to_string(),
        None => title,
    }
}

fn pictograph(title: &str) -> Option<(&str, &str)> {
    let (word, rest) = title.split_once(' ')?;
    let mut chars = word.chars();
    let symbol = chars.next()?;
    let single = matches!(chars.as_str(), "" | "\u{FE0F}");
    let symbolic = matches!(symbol, '\u{2190}'..='\u{2BFF}' | '\u{1F000}'..='\u{1FAFF}');
    let rest = rest.trim_start();
    (single && symbolic && !rest.is_empty()).then(|| (&word[..symbol.len_utf8()], rest))
}
