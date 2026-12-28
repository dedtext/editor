//! One terminal with its shell on a pty and the screen that the shell prints to.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::resume::Snapshot;
use super::screen::{Colors, Mouse, Point, Screen};
use crate::system::Limits;
use crate::system::preferences::Terminal as Choices;
use crate::system::pty::{Output, Pty, Size, Usage};
use crate::system::state::LiveShell;
use crate::system::work;
use crate::workspace::FilePath;

/// The arguments that make a login shell on macOS.
///
/// The desktop of another Unix reads the person's profile at login, and the desktop of macOS does not.
#[cfg(unix)]
const LOGIN: &[&str] = if cfg!(target_os = "macos") { &["-l"] } else { &[] };

/// A shell in a tab.
pub(crate) struct Session {
    /// The folder that the shell started in.
    pub(crate) folder: PathBuf,
    /// The program of the shell.
    pub(crate) shell: PathBuf,
    pub(crate) pty: Option<Pty>,
    pub(crate) screen: Option<Screen>,
    /// The bytes that the pty sent and the screen has not read yet.
    pub(crate) pending: VecDeque<u8>,
    /// The exit code of the shell, or none for a signal.
    pub(crate) exited: Option<Option<i32>>,
    /// Why the shell could not start.
    pub(crate) failed: Option<String>,
    /// The name that Rename Terminal… gave.
    pub(crate) name: Option<String>,
    /// The lines that the view is scrolled up from the bottom.
    pub(crate) scroll: usize,
    /// The part of a line that the wheel has moved and the view has not scrolled yet.
    pub(crate) wheel: f32,
    /// Whether the app received the press of the right button that is still down.
    pub(crate) right_to_app: bool,
    /// The cells that a drag selected and the count of evicted lines at the drag's start.
    pub(crate) selection: Option<(Point, Point, usize)>,
    /// Whether the app rang the bell while the tab was not seen.
    pub(crate) bell: bool,
    /// The exit status of a command that ended while the tab was hidden.
    pub(crate) outcome: Option<Option<i32>>,
    /// The id of the last command that ended, so that each command marks the tab once.
    pub(crate) ended: Option<u64>,
    /// Whether the app last heard that it has the keys, while the app requests focus events.
    pub(crate) focused: Option<bool>,
    /// The size that the pty was last given.
    pub(crate) size: Size,
    /// The size that the pane has had since the time given.
    pub(crate) resizing: Option<(Size, Instant)>,
    /// The time when the screen was last read.
    pub(crate) since: Instant,
    /// The time when the screen last read output.
    pub(crate) printed: Instant,
    /// The time when a key was last sent to the app.
    pub(crate) keyed: Option<Instant>,
    /// Whether the pane adds a line after the screen for the time of a command.
    pub(crate) footed: bool,
    /// The time when a frame first saw the command that runs in the foreground.
    pub(crate) running_since: Option<Instant>,
    foreground: Option<Foreground>,
    pub(crate) find: super::find::Find,
    /// The commands whose output is hidden by id, and the count of lines that still show at the end of each.
    pub(crate) hidden: std::collections::BTreeMap<u64, usize>,
    /// The id of the command that the open menu acts on, if the menu opened over a command.
    pub(crate) menu_command: Option<u64>,
    /// The file or web link that the menu opened over.
    pub(super) menu_target: Option<super::page::Target>,
    /// The group of the command that [`Session::end_command`] last told to end.
    ended_group: Option<u32>,
    /// When the shell took the terminal back after its command ended.
    returned: Option<Instant>,
    /// The output that a restored terminal shows on its first frame.
    pub(crate) restored: Option<Vec<u8>>,
    /// The title that a restored terminal had when its window closed.
    pub(crate) last_title: Option<String>,
    /// The symbol that leads the title.
    pub(crate) symbol: Option<String>,
    /// The time when the symbol last turned into another, such as a frame of an app's spinner.
    pub(crate) symbol_turned: Option<Instant>,
    /// Maps the key of each picture that the screen shows to its texture.
    pub(crate) textures: std::collections::HashMap<u64, egui::TextureHandle>,
    /// The jobs that decode images off the frame.
    decoding: Vec<work::Work<(u64, Option<super::screen::Pixels>)>>,
}

impl Session {
    pub(crate) fn new(folder: PathBuf, choices: &Choices) -> Session {
        Session {
            folder,
            shell: shell(choices.shell.as_deref()),
            pty: None,
            screen: None,
            pending: VecDeque::new(),
            exited: None,
            failed: None,
            name: None,
            scroll: 0,
            wheel: 0.0,
            right_to_app: false,
            selection: None,
            bell: false,
            outcome: None,
            ended: None,
            focused: None,
            size: Size::default(),
            resizing: None,
            since: Instant::now(),
            printed: Instant::now(),
            keyed: None,
            footed: false,
            running_since: None,
            foreground: None,
            find: super::find::Find::default(),
            hidden: std::collections::BTreeMap::new(),
            menu_command: None,
            menu_target: None,
            ended_group: None,
            returned: None,
            restored: None,
            last_title: None,
            symbol: None,
            symbol_turned: None,
            textures: std::collections::HashMap::new(),
            decoding: Vec::new(),
        }
    }

    /// Names the shell's program, such as `zsh`.
    pub(crate) fn shell_name(&self) -> String {
        let name = self.shell.file_name().unwrap_or(self.shell.as_os_str());
        name.to_string_lossy().trim_start_matches('-').to_string()
    }

    /// Shows the output that a closed window saved for a shell that is not running.
    pub(crate) fn show_restored(&mut self, size: Size, colors: Colors, choices: &Choices) {
        let (cols, rows) = (usize::from(size.cols), usize::from(size.rows));
        let mut screen = Screen::new(cols, rows, choices.scrollback, colors);
        screen.resize(cols, rows, size.cell);
        screen.feed(&self.restored.take().unwrap_or_default());
        // The kept output ends where its window closed, so the cursor of its last prompt does not show.
        screen.feed(b"\x1b[?25l");
        (self.screen, self.exited, self.size) = (Some(screen), Some(None), size);
    }

    /// Starts the shell on a pty of `size`.
    pub(crate) fn start(
        &mut self,
        ctx: &egui::Context,
        size: Size,
        colors: Colors,
        choices: &Choices,
    ) {
        let (cols, rows) = (usize::from(size.cols), usize::from(size.rows));
        let mut screen = Screen::new(cols, rows, choices.scrollback, colors);
        screen.resize(cols, rows, size.cell);
        if let Some(old) = self.screen.take() {
            // A restart keeps what the last shell printed above the new prompt.
            screen.feed(&scrollback(&old));
        }
        self.screen = Some(screen);
        (self.size, self.exited, self.failed, self.scroll) = (size, None, None, 0);
        self.pending.clear();
        match Pty::start(ctx, self.command(choices), size) {
            Ok(pty) => self.pty = Some(pty),
            Err(why) => self.failed = Some(why),
        }
    }

    /// Wakes the window of `waker` with the shell's output from now on.
    pub(super) fn wake_for(&self, waker: &work::Waker) {
        if let Some(pty) = &self.pty {
            pty.wake_for(waker.clone());
        }
        self.decoding.iter().for_each(|job| job.wake_for(waker.clone()));
    }

    /// Drops what belongs to the window that the session left, and wakes the window drawing in `ctx` from now on.
    pub(super) fn enter(&mut self, ctx: &egui::Context) {
        self.wake_for(&work::Waker::new(ctx));
        // The next frame judges the command in the foreground again, with a job that wakes this window.
        self.foreground = None;
        self.textures.clear();
        (self.right_to_app, self.menu_command, self.menu_target) = (false, None, None);
        ctx.request_repaint();
    }

    /// Stops the reader of the shell at the reader's next poll, without waiting as [`Session::carry`] does.
    pub(crate) fn stop_reading(&self) {
        #[cfg(unix)]
        if let Some(pty) = &self.pty {
            pty.stop_reading();
        }
    }

    /// Stops reading the running shell so that a new build reads it, and keeps its screen for the new build.
    ///
    /// The shell is none where it is not running, or where its reader did not stop within `limit`.
    pub(crate) fn carry(&mut self, limit: Duration) -> (Snapshot, Option<LiveShell>) {
        #[cfg(unix)]
        let live = match self.pty.as_mut().filter(|_| self.exited.is_none()) {
            Some(pty) => {
                let (outputs, live) = pty.detach(limit);
                self.absorb(outputs);
                live.map(|(pty, pid)| LiveShell { pty, pid })
            }
            None => None,
        };
        #[cfg(not(unix))]
        let live = {
            _ = limit;
            None
        };
        let Some(screen) = &mut self.screen else {
            let text = String::from_utf8_lossy(self.restored.as_deref().unwrap_or_default());
            return (Snapshot { text: text.into_owned(), ..Snapshot::default() }, None);
        };
        // What the shell printed before the reader stopped belongs to the screen that the new build shows.
        screen.feed(&self.pending.drain(..).collect::<Vec<u8>>());
        screen.release(Duration::ZERO);
        let (cols, rows) = screen.size();
        let snapshot = Snapshot {
            cols: u16::try_from(cols).unwrap_or(u16::MAX),
            rows: u16::try_from(rows).unwrap_or(u16::MAX),
            cell: self.size.cell,
            text: super::resume::escapes(screen),
            alternate: screen.alternate(),
        };
        (snapshot, live)
    }

    /// Finds a command that ended since the last call after it ran longer than `interactive`, and gives its exit status.
    ///
    /// Each command gives its status once.
    pub(crate) fn take_outcome(&mut self, interactive: Duration) -> Option<Option<i32>> {
        let screen = self.screen.as_ref()?;
        let ended = screen.commands().iter().rev().find(|command| command.ended.is_some());
        let last = ended.filter(|command| Some(command.id) != self.ended);
        self.ended = ended.map(|command| command.id);
        let long = last.and_then(|c| c.duration()).is_some_and(|duration| duration > interactive);
        last.filter(|c| c.started.is_some() && long).map(|c| c.status)
    }

    /// Reads the shell of a restart again after the restart failed.
    #[cfg(unix)]
    pub(crate) fn stay(&mut self, ctx: &egui::Context) {
        let Some(pty) = self.pty.take_if(|pty| pty.detached()) else { return };
        match pty.resume(ctx) {
            Ok(pty) => self.pty = Some(pty),
            Err(why) => self.failed = Some(why),
        }
    }

    /// Shows `snapshot` and reads the running shell `pid` on the pty `master` that this editor inherited.
    #[cfg(unix)]
    pub(crate) fn reattach(
        &mut self,
        ctx: &egui::Context,
        (master, pid): (std::os::fd::OwnedFd, u32),
        snapshot: Snapshot,
        choices: &Choices,
    ) {
        let (cols, rows) = (usize::from(snapshot.cols.max(1)), usize::from(snapshot.rows.max(1)));
        let mut screen = Screen::new(cols, rows, choices.scrollback, Colors::default());
        screen.resize(cols, rows, snapshot.cell);
        screen.feed(snapshot.text.as_bytes());
        self.screen = Some(screen);
        self.size =
            Size { cols: snapshot.cols.max(1), rows: snapshot.rows.max(1), cell: snapshot.cell };
        match Pty::adopt(ctx, master, pid) {
            Ok(pty) => {
                // A full-screen app keeps state that the screen does not carry, such as its scrolling region.
                if snapshot.alternate {
                    pty.redraw();
                }
                self.pty = Some(pty);
            }
            Err(why) => self.failed = Some(why),
        }
    }

    /// The command that starts the shell in its folder.
    fn command(&self, choices: &Choices) -> std::process::Command {
        let folder = if self.folder.is_dir() { self.folder.clone() } else { home() };
        #[cfg(unix)]
        let mut command = work::terminal(&self.shell, LOGIN, &folder);
        #[cfg(not(unix))]
        let mut command = work::command(&self.shell, [] as [&str; 0], &folder);
        command.env("TERM", "xterm-256color").env("COLORTERM", "truecolor");
        command
            .env("TERM_PROGRAM", choices.user_agent.name())
            .env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));
        #[cfg(target_os = "macos")]
        if let Some(lang) = crate::system::locale::lang() {
            command.env("LANG", lang);
        }
        command.env("PWD", &folder);
        // The mark of the detached editor is left out, so that `ded` in the shell sends its files to this editor.
        command.env_remove("DED_DETACHED");
        // A test's shell reads only the variables that it needs, and its own folder as home.
        #[cfg(test)]
        command
            .env_clear()
            .env("PATH", "/bin:/usr/bin")
            .env("HOME", &folder)
            .env("TERM", "xterm-256color");
        use crate::drivers::shell::integration;
        if choices.shell_integration
            && let Some(shell) = integration::Shell::from_program(&self.shell)
        {
            let folder = crate::system::storage::cache().join("shell");
            _ = integration::prepare(shell, &mut command, &folder);
        }
        command
    }

    /// Moves the bytes and the exit that the job of the pty sent into the session.
    fn absorb(&mut self, outputs: Vec<Output>) {
        for output in outputs {
            match output {
                Output::Bytes(bytes) => self.pending.extend(bytes),
                Output::Exited(code) => self.exited = Some(code),
                Output::Started(_) => {}
            }
        }
    }

    /// Whether the screen changed after it reads as many bytes that the pty sent as `limits` allow in a frame.
    ///
    /// The images that the bytes send are decoded off the frame, and the screen takes their pixels as they arrive.
    pub(crate) fn read(&mut self, ctx: &egui::Context, limits: &crate::system::Limits) -> bool {
        let decoded = self.take_decoded();
        let changed = self.read_pty(limits);
        self.decode(ctx, limits.image_budget);
        changed || decoded
    }

    /// Whether any pixels arrived from the jobs.
    fn take_decoded(&mut self) -> bool {
        let mut decoded = false;
        let screen = &mut self.screen;
        self.decoding.retain_mut(|job| {
            // A job ends after its last send, so a job that had ended before the take sent everything.
            let ended = job.outcome().is_some();
            for (key, pixels) in job.take() {
                if let Some(screen) = screen {
                    screen.deliver(key, pixels);
                }
                decoded = true;
            }
            !ended
        });
        decoded
    }

    /// Starts a job that decodes the images that the screen has not decoded.
    fn decode(&mut self, ctx: &egui::Context, limit: usize) {
        let Some(screen) = &mut self.screen else { return };
        let undecoded = screen.take_undecoded();
        if undecoded.is_empty() {
            return;
        }
        self.decoding.push(work::Work::start(ctx, None, move |job| {
            for (key, encoded) in undecoded {
                job.send((key, encoded.decode(limit)));
            }
            Ok(())
        }));
    }

    fn read_pty(&mut self, limits: &crate::system::Limits) -> bool {
        let Some(pty) = &mut self.pty else { return false };
        let outputs = pty.take();
        self.failed = pty.failure();
        self.absorb(outputs);
        let Some(screen) = &mut self.screen else { return false };
        screen.limit_images(limits.image_budget);
        let mut changed = screen.release(limits.refresh).is_none() && !self.pending.is_empty();
        if !self.pending.is_empty() {
            let take = self.pending.len().min(limits.frame_bytes);
            let bytes: Vec<u8> = self.pending.drain(..take).collect();
            screen.feed(&bytes);
            self.since = Instant::now();
            self.printed = self.since;
            changed = true;
        }
        let replies = screen.take_replies();
        if let Some(pty) = &self.pty {
            pty.write(replies);
        }
        if screen.take_reset() {
            self.selection = None;
        }
        if (self.exited.is_some() || self.failed.is_some()) && self.pending.is_empty() {
            self.pty = None;
        }
        changed
    }

    /// Reports whether the pane gained or lost the keys, while the app requests focus events (1004).
    ///
    /// An app that turns the mode on assumes that it has the keys, so only a pane without them is reported then.
    pub(crate) fn report_focus(&mut self, focused: bool) {
        let (Some(screen), Some(pty)) = (&self.screen, &self.pty) else { return };
        if !screen.modes().focus {
            self.focused = None;
            return;
        }
        if self.focused.unwrap_or(true) != focused {
            pty.write(if focused { b"\x1b[I".to_vec() } else { b"\x1b[O".to_vec() });
        }
        self.focused = Some(focused);
    }

    /// Whether the shell runs.
    pub(crate) fn running(&self) -> bool {
        self.pty.is_some() && self.exited.is_none()
    }

    /// The command line or the program that runs in the shell now.
    pub(crate) fn command_running(&self) -> Option<String> {
        let pty = self.pty.as_ref().filter(|_| self.exited.is_none())?;
        let group = pty.foreground()?;
        let marked = self.screen.as_ref().and_then(|s| s.commands().back().filter(|c| c.running()));
        let marked = marked.and_then(|command| command.text.clone());
        marked.or_else(|| Pty::name(group)).or_else(|| Some(self.shell_name()))
    }

    /// Whether the shell has yet to show its next prompt after its command is told to end.
    ///
    /// A prompt counts as shown once the output has been still for `still`. A shell that starts another command in turn
    /// ends that one too.
    pub(crate) fn end_command(&mut self, still: Duration) -> bool {
        let Some(pty) = self.pty.as_ref().filter(|_| self.exited.is_none()) else {
            return !self.pending.is_empty();
        };
        match pty.foreground() {
            Some(group) => {
                if self.ended_group.replace(group) != Some(group) {
                    Pty::terminate(group);
                }
                self.returned = None;
                true
            }
            None if self.ended_group.is_none() => false,
            None => {
                let returned = *self.returned.get_or_insert_with(Instant::now);
                !self.pending.is_empty() || returned.max(self.printed).elapsed() < still
            }
        }
    }

    /// Whether a command runs in the foreground of the main screen and does not seem to wait for a person.
    ///
    /// A command that left the cursor after the text on its line, as a prompt such as `Password:` does, waits once
    /// its output has been still for `still`. An app that reads the pointer is never busy.
    pub(crate) fn busy(&self, still: Duration) -> bool {
        let Some(screen) = &self.screen else { return false };
        if self.command_running().is_none()
            || screen.alternate()
            || screen.modes().mouse != Mouse::Off
        {
            return false;
        }
        if screen.commands().back().is_some_and(|command| !command.running()) {
            return false;
        }
        let at_start = screen.cursor().is_none_or(|(col, _)| col == 0);
        at_start || self.printed.elapsed() < still
    }

    /// Notes whether a command runs in the foreground, for [`Session::ran_long`] and [`Session::waits`].
    ///
    /// The arguments of a new group are read after `limits.quiet`, because a shell first forks and then starts the
    /// program. A busy group that is not a known waiter is then sampled each `limits.interactive`.
    pub(crate) fn note_running(&mut self, ctx: &egui::Context, limits: &Limits) {
        let running = self.command_running().is_some();
        self.running_since = running.then(|| self.running_since.unwrap_or_else(Instant::now));
        let group = self.pty.as_ref().and_then(Pty::foreground);
        if self.foreground.as_ref().map(|foreground| foreground.group) != group {
            self.foreground = group.map(Foreground::new);
        }
        // Only a busy group shows a spinner or an hourglass, so no other group is worth a sample.
        let busy = self.busy(limits.quiet);
        let (Some(pty), Some(foreground)) = (&self.pty, &mut self.foreground) else { return };
        if foreground.since.elapsed() < limits.quiet {
            return;
        }
        if foreground.waits.is_none() {
            let group = foreground.group;
            let waits =
                Pty::arguments(group).is_some_and(|arguments| super::wait::waits(&arguments));
            foreground.waits = Some(waits && pty.group_size(group) == Some(1));
        }
        match foreground.waits == Some(false) && busy {
            true => foreground.sample(ctx, limits, self.printed),
            false => foreground.forget_samples(),
        }
    }

    /// Whether a job samples the foreground group or a sample of it is kept.
    #[cfg(all(test, unix))]
    pub(crate) fn sampled(&self) -> bool {
        self.foreground.as_ref().is_some_and(Foreground::sampled)
    }

    /// Whether the foreground group only waits.
    ///
    /// A program such as `sleep` waits by its job, and any other waits once it neither prints nor computes.
    pub(crate) fn waits(&self) -> bool {
        (self.foreground.as_ref())
            .is_some_and(|foreground| foreground.waits == Some(true) || foreground.idle)
    }

    /// Whether the command in the foreground has run longer than `long`.
    ///
    /// A command that the shell marked counts from its start, and any other from the frame that first saw it.
    pub(crate) fn ran_long(&self, long: Duration) -> bool {
        let marked = (self.screen.as_ref())
            .and_then(|screen| screen.commands().back().filter(|command| command.running()))
            .and_then(|command| command.started);
        marked.or(self.running_since).is_some_and(|since| since.elapsed() > long)
    }

    /// The folder that the shell last reported, or else the folder that the shell started in.
    pub(crate) fn folder_now(&self) -> &Path {
        self.screen.as_ref().and_then(Screen::folder).unwrap_or(&self.folder)
    }

    /// Titles the session's tab.
    ///
    /// A name that Rename Terminal… gave wins, then a title that the app sets, then the command that runs, and at a
    /// prompt the name of the shell's folder.
    pub(crate) fn title(&self) -> String {
        self.own_title().unwrap_or_else(|| {
            let screen = self.screen.as_ref();
            let marked = screen.is_some_and(|s| !s.commands().is_empty() || s.folder().is_some());
            match marked {
                true => folder_name(self.folder_now()),
                false => self.shell_name(),
            }
        })
    }

    /// Titles the session's row.
    ///
    /// At a prompt the row names the last command that the shell marked, and the shell until there is one.
    pub(crate) fn row_title(&self) -> String {
        (self.own_title())
            .or_else(|| self.screen.as_ref().and_then(last_command))
            .unwrap_or_else(|| self.shell_name())
    }

    /// Titles the session by the name that Rename Terminal… gave, the app or the command.
    fn own_title(&self) -> Option<String> {
        if let Some(name) = &self.name {
            return Some(name.clone());
        }
        if let Some(title) = self.last_title.as_ref().filter(|_| !self.running()) {
            return Some(title.clone());
        }
        let screen = self.screen.as_ref();
        if let Some(title) = screen.and_then(Screen::title).filter(|_| self.running()) {
            return Some(title.to_owned());
        }
        self.command_running()
    }
}

/// Reads the first line of the newest command line of `screen`, and hides its secrets.
pub(super) fn last_command(screen: &Screen) -> Option<String> {
    let text = screen.commands().iter().rev().find_map(|command| {
        let line = command.text.as_deref()?.lines().next()?.trim();
        (!line.is_empty()).then_some(line)
    })?;
    Some(super::restore::hidden(text))
}

/// Names `folder` for a tab or a row.
pub(crate) fn folder_name(folder: &Path) -> String {
    if folder == home() {
        return "~".into();
    }
    let name = folder.file_name().map(|name| name.to_string_lossy().into_owned());
    name.unwrap_or_else(|| FilePath::from(&*folder).to_string())
}

/// Writes the whole path of `folder` from `~` under home.
pub(crate) fn from_home(folder: &Path) -> String {
    match folder.strip_prefix(home()) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", FilePath::from(rest)),
        Err(_) => FilePath::from(folder).to_string(),
    }
}

pub(crate) fn home() -> PathBuf {
    std::env::home_dir().unwrap_or_else(|| PathBuf::from("/"))
}

/// Picks `chosen` or else the person's login shell.
pub(crate) fn shell(chosen: Option<&str>) -> PathBuf {
    match chosen.filter(|shell| !shell.trim().is_empty()) {
        Some(shell) => PathBuf::from(shell),
        None => login_shell(),
    }
}

/// The person's login shell, or `/bin/sh` where it is not known.
pub(crate) fn login_shell() -> PathBuf {
    if cfg!(test) {
        return PathBuf::from("/bin/sh");
    }
    account_shell().unwrap_or_else(|| PathBuf::from("/bin/sh"))
}

#[cfg(not(unix))]
fn account_shell() -> Option<PathBuf> {
    std::env::var_os("COMSPEC").map(PathBuf::from)
}

#[cfg(unix)]
fn account_shell() -> Option<PathBuf> {
    // SAFETY: `getpwuid` returns a pointer to a record that stays valid until the next call of the `getpw` family, and
    // the shell's path is copied out of it at once.
    let shell = unsafe {
        let record = libc::getpwuid(libc::getuid());
        if record.is_null() || (*record).pw_shell.is_null() {
            return None;
        }
        std::ffi::CStr::from_ptr((*record).pw_shell).to_string_lossy().into_owned()
    };
    Some(PathBuf::from(shell)).filter(|shell| shell.is_file())
}

/// Encodes the main screen of `old` to print again at the top of a new screen.
fn scrollback(old: &Screen) -> Vec<u8> {
    let (_, rows) = old.size();
    let lines = old.history() + rows;
    let rows = old.rows(0, lines);
    let mut text = String::new();
    for row in &rows {
        let line: String = row.cells.iter().map(|cell| cell.ch).collect();
        text.push_str(if row.wraps { &line } else { line.trim_end() });
        if !row.wraps {
            text.push_str("\r\n");
        }
    }
    let text = text.trim_end_matches("\r\n").to_string();
    if text.is_empty() { Vec::new() } else { format!("{text}\r\n").into_bytes() }
}

/// The group in a terminal's foreground.
struct Foreground {
    group: u32,
    /// The time when a frame first saw the group.
    since: Instant,
    /// Whether the group only waits, or `None` until its arguments are read.
    waits: Option<bool>,
    /// Whether the last two samples found the group idle.
    idle: bool,
    /// The time of the last sample and the usage that it read.
    last: Option<(Instant, Option<Usage>)>,
    sampling: Option<work::Work<(Instant, Option<Usage>)>>,
}

impl Foreground {
    fn new(group: u32) -> Foreground {
        Foreground {
            group,
            since: Instant::now(),
            waits: None,
            idle: false,
            last: None,
            sampling: None,
        }
    }

    /// Drops the samples so that a group that is busy again starts its judgment over.
    fn forget_samples(&mut self) {
        (self.idle, self.last) = (false, None);
    }

    /// Whether a job samples the group or a sample is kept.
    #[cfg(all(test, unix))]
    fn sampled(&self) -> bool {
        self.sampling.is_some() || self.last.is_some()
    }

    /// Judges the sample that the job read, and starts the next job once `limits.interactive` has passed.
    fn sample(&mut self, ctx: &egui::Context, limits: &Limits, printed: Instant) {
        for (at, after) in work::poll(&mut self.sampling).0 {
            if let (Some((then, Some(before))), Some(after)) = (&self.last, &after) {
                let window = at.saturating_duration_since(*then);
                self.idle = super::wait::idle(self.idle, before, after, window, printed > *then);
            }
            self.last = Some((at, after));
        }
        let unknown = matches!(self.last, Some((_, None)));
        let due = self.last.as_ref().is_none_or(|(at, _)| at.elapsed() >= limits.interactive);
        if self.sampling.is_none() && due && !unknown {
            let group = self.group;
            // A deadline would wake the window when it passes, which would then start the next sample.
            self.sampling = Some(work::Work::start(ctx, None, move |job| {
                job.send((Instant::now(), Pty::usage(group)));
                Ok(())
            }));
        }
    }
}
