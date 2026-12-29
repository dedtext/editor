//! Runs work "off the frame" on a thread of its own.

use std::any::Any;
use std::collections::VecDeque;
use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

mod group;
#[cfg(test)]
pub mod testing;
mod waker;

pub use waker::{Waker, move_viewport};

use group::Group;

use super::search_path;

/// The number of bytes at the end of a process's stderr that are kept for its failure message.
const STDERR_TAIL: usize = 4096;

/// The bytes of a job's stack.
///
/// The SVG reader nests up to 1024 groups and overflows a thread's usual 2 MiB in a build without optimizations.
const STACK: usize = 16 << 20;

/// The groups of every process that a `Work` started.
///
/// Locked while a process is started, because a process forked by another thread meanwhile would inherit the pipes that
/// the standard library has not yet marked close-on-exec on macOS.
static GROUPS: Mutex<Vec<Group>> = Mutex::new(Vec::new());

/// Locks `mutex` even after a thread panicked while holding the lock.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Work<T> {
    items: Receiver<T>,
    shared: Arc<Shared>,
    deadline: Option<Instant>,
    /// Whether the last `take` saw the outcome before draining, so that it got everything sent before the outcome.
    finished: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Done,
    Failed(String),
    TimedOut,
    Cancelled,
}

impl Outcome {
    /// Describes a failure by its message and any other outcome by its name.
    pub fn why(&self) -> String {
        if let Outcome::Failed(why) = self { why.clone() } else { format!("{self:?}") }
    }
}

/// Describes a panic by the message in its `payload`.
fn crash(payload: &(dyn Any + Send)) -> String {
    let message = payload.downcast_ref::<&str>().copied();
    match message.or_else(|| payload.downcast_ref::<String>().map(String::as_str)) {
        Some(message) => format!("the task crashed: {message}"),
        None => "the task crashed".to_string(),
    }
}

/// Drains the values that the work in `slot` sent, and empties `slot` once the work ends, returning its outcome.
pub fn poll<T: Send + 'static>(slot: &mut Option<Work<T>>) -> (Vec<T>, Option<Outcome>) {
    let Some(work) = slot else { return (Vec::new(), None) };
    let (items, outcome) = (work.take(), work.outcome().cloned());
    if outcome.is_some() {
        *slot = None;
    }
    (items, outcome)
}

struct Shared {
    outcome: OnceLock<Outcome>,
    cancelled: AtomicBool,
    /// Locked while a process is started.
    groups: Mutex<Vec<Group>>,
    grace: Duration,
    waker: Mutex<Waker>,
}

impl Shared {
    /// Sets `outcome` unless one is set, and then ends its groups on a thread of their own.
    fn finish(&self, outcome: Outcome, cancel: bool) {
        if self.outcome.set(outcome).is_ok() {
            self.cancelled.store(cancel, Ordering::SeqCst);
            let (groups, grace) = (std::mem::take(&mut *lock(&self.groups)), self.grace);
            if !groups.is_empty() {
                thread::spawn(move || terminate(&groups, grace));
            }
        }
    }

    #[cfg(unix)]
    fn adopt(&self, id: u32) {
        let Ok(id) = libc::pid_t::try_from(id) else { return };
        let (mut groups, mut all) = (lock(&self.groups), lock(&GROUPS));
        let group = Group::new(id);
        groups.push(group.clone());
        all.push(group);
    }

    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Wakes outside the lock, because a repaint may call back into the frame.
    fn wake(&self) {
        let waker = lock(&self.waker).clone();
        waker.wake();
    }
}

impl<T: Send + 'static> Work<Result<T, String>> {
    /// Drains its results and returns the last, or the error `lost` where it ended without one.
    pub fn result(&mut self, lost: &str) -> Option<Result<T, String>> {
        let sent = self.take().pop();
        sent.or_else(|| self.outcome().map(|outcome| Err(format!("{lost}: {outcome:?}"))))
    }
}

impl<T: Send + 'static> Work<T> {
    /// Runs `body` off the frame until `deadline` passes.
    pub fn start(
        ctx: &egui::Context,
        deadline: Option<Duration>,
        body: impl FnOnce(&Job<T>) -> Result<(), String> + Send + 'static,
    ) -> Work<T> {
        Work::start_graced(ctx, deadline, limits(ctx).stop_grace, body)
    }

    /// Runs `body` as [`Work::start`] does, waking the viewport of `waker` in place of the one drawing now.
    #[cfg(feature = "webview")]
    pub fn start_for(
        waker: &Waker,
        deadline: Option<Duration>,
        body: impl FnOnce(&Job<T>) -> Result<(), String> + Send + 'static,
    ) -> Work<T> {
        Work::begin(waker.clone(), deadline, limits(waker.ctx()).stop_grace, body)
    }

    /// Runs `body` as [`Work::start`] does, giving its stopped groups `grace` from `SIGTERM` to `SIGKILL`.
    /// On Windows a stopped group ends at once.
    pub fn start_graced(
        ctx: &egui::Context,
        deadline: Option<Duration>,
        grace: Duration,
        body: impl FnOnce(&Job<T>) -> Result<(), String> + Send + 'static,
    ) -> Work<T> {
        Work::begin(Waker::new(ctx), deadline, grace, body)
    }

    fn begin(
        waker: Waker,
        deadline: Option<Duration>,
        grace: Duration,
        body: impl FnOnce(&Job<T>) -> Result<(), String> + Send + 'static,
    ) -> Work<T> {
        let (sender, items) = mpsc::channel();
        let (outcome, cancelled) = (OnceLock::new(), AtomicBool::new(false));
        #[cfg(test)]
        let running = deadline.map(|_| testing::Running::start(waker.ctx()));
        if let Some(deadline) = deadline {
            waker.wake_after(deadline);
        }
        let (groups, waker) = (Mutex::default(), Mutex::new(waker));
        let shared = Arc::new(Shared { outcome, cancelled, groups, grace, waker });
        let job = Job { sender, shared: shared.clone() };
        let spawned = thread::Builder::new().stack_size(STACK).spawn(move || {
            #[cfg(test)]
            let _running = running;
            let result = catch_unwind(AssertUnwindSafe(|| body(&job)));
            // The match borrows the panic's payload, because dropping a payload can panic too.
            let outcome = match &result {
                Ok(Ok(())) => Outcome::Done,
                Ok(Err(why)) => Outcome::Failed(why.clone()),
                Err(payload) => Outcome::Failed(crash(payload.as_ref())),
            };
            job.shared.finish(outcome, false);
            job.shared.wake();
        });
        if let Err(why) = spawned {
            shared.finish(Outcome::Failed(format!("the task did not start: {why}")), false);
            shared.wake();
        }
        Work { items, shared, deadline: deadline.map(|d| Instant::now() + d), finished: false }
    }

    /// Returns the values that it sent since the last call without waiting and cancels the job past its deadline.
    pub fn take(&mut self) -> Vec<T> {
        if self.deadline.is_some_and(|d| Instant::now() >= d) {
            self.shared.finish(Outcome::TimedOut, true);
        }
        // The job sends before it sets its outcome, so once that is seen here every item it sent is in the channel.
        self.finished = self.shared.outcome.get().is_some();
        self.items.try_iter().collect()
    }

    /// Wakes the viewport of `waker` from now on, for work that moves to another window.
    pub fn wake_for(&self, waker: Waker) {
        *lock(&self.shared.waker) = waker;
    }

    /// Waits up to `limit` for the next value.
    pub fn wait(&mut self, limit: Duration) -> Option<T> {
        self.items.recv_timeout(limit).ok()
    }

    /// Returns how the work ended, or none until a `take` or `cancel` has passed on everything sent before then.
    pub fn outcome(&self) -> Option<&Outcome> {
        self.shared.outcome.get().filter(|_| self.finished)
    }

    /// Sends `SIGINT` to the groups of its processes and lets them go on.
    ///
    /// On Windows it ends them, because Windows has no signal for a process without a console.
    pub fn interrupt(&self) {
        lock(&self.shared.groups).iter().for_each(Group::interrupt);
    }

    /// Sends `SIGHUP` to the groups of its processes.
    #[cfg(unix)]
    pub fn hang_up(&self) {
        lock(&self.shared.groups).iter().for_each(Group::hang_up);
    }

    /// Adopts a group as [`Job::adopt`] does while the work goes on.
    #[cfg(unix)]
    pub fn adopt(&self, id: u32) {
        if self.shared.outcome.get().is_none() {
            self.shared.adopt(id);
        }
    }

    /// Stops it, ending its processes' groups.
    pub fn cancel(&mut self) {
        self.shared.finish(Outcome::Cancelled, true);
        self.finished = true;
    }
}

impl<T> Drop for Work<T> {
    fn drop(&mut self) {
        self.shared.finish(Outcome::Cancelled, true);
    }
}

pub struct Job<T> {
    sender: Sender<T>,
    shared: Arc<Shared>,
}

impl<T> Job<T> {
    /// Whether the work was cancelled.
    pub fn cancelled(&self) -> bool {
        self.shared.cancelled()
    }

    /// Lets go of the groups of its processes, so that they outlive the job and the editor.
    #[cfg(unix)]
    pub fn release(&self) {
        let groups = std::mem::take(&mut *lock(&self.shared.groups));
        lock(&GROUPS).retain(|g| !groups.contains(g));
    }

    /// Adopts the group that the process `id` leads.
    ///
    /// Another job or another editor started the process. The group then ends on cancel, deadline or quit, as the group of a process that the job started does.
    #[cfg(unix)]
    pub fn adopt(&self, id: u32) {
        self.shared.adopt(id);
    }

    /// Hands `item` to the frame and wakes it, false once the work is cancelled.
    pub fn send(&self, item: T) -> bool {
        let sent = !self.shared.cancelled() && self.sender.send(item).is_ok();
        self.shared.wake();
        sent
    }

    /// Starts `command` in a session that ends on cancel, deadline or quit.
    ///
    /// Its messages name the program by its file name, though the command may give the program's full path.
    pub fn spawn(&self, command: Command, stdin: Stdin) -> Result<Process, String> {
        self.spawn_logged(command, stdin, None)
    }

    /// Starts `command` and calls `each` on its own thread with each line of stderr.
    ///
    /// A line is passed without its line end, and a byte that is not UTF-8 is read as U+FFFD. A carriage return ends a
    /// line too, so that the states of a program's progress are passed as they come.
    pub fn spawn_logged(
        &self,
        mut command: Command,
        stdin: Stdin,
        mut each: Option<Box<dyn FnMut(String) + Send>>,
    ) -> Result<Process, String> {
        let program = Path::new(command.get_program()).file_name().unwrap_or_default();
        let program = program.to_string_lossy().into_owned();
        match stdin {
            #[cfg(unix)]
            Stdin::FromCommand => {}
            Stdin::Closed => _ = command.stdin(Stdio::null()),
            Stdin::Bytes(_) | Stdin::Stream(_) => _ = command.stdin(Stdio::piped()),
        }
        group::contain();
        #[cfg(all(unix, test))]
        testing::end_groups_at_exit();
        let (mut groups, mut all) = (lock(&self.shared.groups), lock(&GROUPS));
        if self.shared.cancelled() {
            return Err(format!("`{program}` was cancelled"));
        }
        let mut child = command.spawn().map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => format!("`{program}` is not installed"),
            _ => format!("`{program}` could not start: {e}"),
        })?;
        let group = group::adopt(&child).map_err(|e| {
            let _ = child.kill();
            format!("`{program}` could not start: {e}")
        })?;
        groups.push(group.clone());
        all.push(group.clone());
        drop((groups, all));
        match (child.stdin.take(), stdin) {
            (Some(mut input), Stdin::Stream(chunks)) => drop(thread::spawn(move || {
                chunks
                    .iter()
                    .try_for_each(|chunk| input.write_all(&chunk).and_then(|()| input.flush()))
            })),
            (Some(mut input), Stdin::Bytes(bytes)) => {
                drop(thread::spawn(move || input.write_all(&bytes)))
            }
            _ => {}
        }
        let tail = Arc::new(Mutex::new(VecDeque::new()));
        let (open, eof) = mpsc::channel::<()>();
        if let Some(mut stderr) = child.stderr.take() {
            let tail = tail.clone();
            thread::spawn(move || {
                let (_open, mut buffer, mut line) = (open, [0; 1024], Vec::new());
                let mut returned = false;
                while let Ok(length @ 1..) = stderr.read(&mut buffer) {
                    let mut tail = lock(&tail);
                    tail.extend(&buffer[..length]);
                    let over = tail.len().saturating_sub(STDERR_TAIL);
                    tail.drain(..over);
                    drop(tail);
                    let Some(each) = each.as_mut() else { continue };
                    for &byte in &buffer[..length] {
                        // The line feed of a CRLF ends the line that its carriage return has ended already.
                        let ended = std::mem::replace(&mut returned, byte == b'\r');
                        match byte {
                            b'\n' if ended => {}
                            b'\n' | b'\r' => {
                                each(String::from_utf8_lossy(&line).into_owned());
                                line.clear();
                            }
                            _ => line.push(byte),
                        }
                    }
                }
                if let Some(each) = each.as_mut().filter(|_| !line.is_empty()) {
                    each(String::from_utf8_lossy(&line).into_owned());
                }
            });
        }
        let (exited, status) = mpsc::channel();
        let stdout = child.stdout.take();
        #[cfg(unix)]
        let id = child.id();
        thread::spawn(move || {
            let _ = exited.send(child.wait());
            if !group.alive() {
                lock(&GROUPS).retain(|g| *g != group);
            }
        });
        Ok(Process {
            program,
            #[cfg(unix)]
            id,
            stdout,
            tail,
            eof,
            status,
        })
    }
}

pub enum Stdin {
    Closed,
    /// The stdin that the command was given, such as a terminal.
    #[cfg(unix)]
    FromCommand,
    /// These bytes, written by a thread, then closed.
    Bytes(Vec<u8>),
    /// The bytes that the frame sends with `try_send`, written by a thread until the sender is dropped.
    Stream(Receiver<Vec<u8>>),
}

pub struct Process {
    program: String,
    #[cfg(unix)]
    id: u32,
    stdout: Option<ChildStdout>,
    tail: Arc<Mutex<VecDeque<u8>>>,
    /// Disconnected once its stderr is closed.
    eof: Receiver<()>,
    status: Receiver<std::io::Result<ExitStatus>>,
}

impl Process {
    /// Reads the process id.
    ///
    /// The process leads a group with the same id.
    #[cfg(unix)]
    pub fn id(&self) -> u32 {
        self.id
    }

    /// Waits for the process to exit and returns how it exited.
    #[cfg(unix)]
    pub fn status(self) -> Result<ExitStatus, String> {
        self.status.recv().map_err(|e| e.to_string())?.map_err(|e| e.to_string())
    }

    /// Its stdout, an error after the first call.
    pub fn stdout(&mut self) -> Result<ChildStdout, String> {
        self.stdout.take().ok_or_else(|| format!("`{}` has no stdout left", self.program))
    }

    /// Waits for the process to exit, `Err` with the code or signal and last line of stderr unless it exited with 0.
    pub fn wait(self) -> Result<(), String> {
        let program = &self.program;
        let status = self.status.recv().map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
        if status.success() {
            return Ok(());
        }
        let _ = self.eof.recv_timeout(Duration::from_millis(100));
        let how = match (status.code(), group::signal(&status)) {
            (Some(code), _) => format!("`{program}` exited with {code}"),
            (_, signal) => format!("`{program}` was ended by signal {}", signal.unwrap_or(0)),
        };
        let tail = String::from_utf8_lossy(lock(&self.tail).make_contiguous()).into_owned();
        Err(match tail.lines().map(str::trim).rfind(|line| !line.is_empty()) {
            Some(line) => format!("{how}: {line}"),
            None => how,
        })
    }
}

/// Builds a command of `program` with `args` in `root` in a session of its own.
///
/// The process searches [`search_path::path`], and so does the start of a `program` that is only a name.
/// On Windows it opens no console.
pub fn command(
    program: impl AsRef<OsStr>,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
    root: &Path,
) -> Command {
    let mut command = Command::new(program);
    command.args(args).current_dir(root).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(path) = search_path::path() {
        command.env("PATH", path);
    }
    group::prepare(&mut command);
    command
}

/// Builds a command of `program` with `args` in `root` that runs in a session of its own.
///
/// The session's controlling terminal is the terminal that the caller gives as the command's stdin.
#[cfg(unix)]
pub fn terminal(
    program: impl AsRef<OsStr>,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
    root: &Path,
) -> Command {
    let mut command = Command::new(program);
    command.args(args).current_dir(root);
    group::prepare_terminal(&mut command);
    command
}

/// Starts `command` when no `Work` is starting a process.
///
/// The process is not ended when the editor quits, so a window that it opens outlives the editor.
pub fn spawn(command: &mut Command) -> std::io::Result<Child> {
    let _groups = lock(&GROUPS);
    group::spawn_detached(command)
}

/// Ends every process that any `Work` started, gently and then by force within `grace`.
///
/// A test that calls `end_all`, or quits an app that does, runs through `testing::isolated`.
pub fn end_all(grace: Duration) {
    let groups = std::mem::take(&mut *lock(&GROUPS));
    terminate(&groups, grace);
}

/// Calls `each` with every line of `source` until it returns false.
pub fn lines(source: impl Read, mut each: impl FnMut(String) -> bool) -> Result<(), String> {
    let (mut source, mut line) = (BufReader::new(source), Vec::new());
    while source.read_until(b'\n', &mut line).map_err(|e| e.to_string())? > 0 {
        let text = line.strip_suffix(b"\n").unwrap_or(&line);
        if !each(String::from_utf8_lossy(text.strip_suffix(b"\r").unwrap_or(text)).into_owned()) {
            break;
        }
        line.clear();
    }
    Ok(())
}

/// Ends each of `groups` gently and then by force `grace` later.
fn terminate(groups: &[Group], grace: Duration) {
    group::terminate(groups, grace);
    lock(&GROUPS).retain(|g| !groups.contains(g));
}

/// The limits that `Work` reads.
#[derive(Clone, Copy)]
pub struct Limits {
    /// From `SIGTERM` to `SIGKILL` of a stopped group. Windows ends a stopped group at once.
    pub stop_grace: Duration,
    /// From the editor quitting to `SIGKILL` of every group still alive.
    pub quit_grace: Duration,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits { stop_grace: Duration::from_millis(2000), quit_grace: Duration::from_millis(500) }
    }
}

/// Makes `limits` the limits of the work that `ctx` wakes.
#[cfg(test)]
pub fn set_limits(ctx: &egui::Context, limits: Limits) {
    ctx.data_mut(|data| data.insert_temp(egui::Id::unique("work::Limits"), limits));
}

/// Returns the limits that [`set_limits`] gave `ctx`, or the defaults.
pub fn limits(ctx: &egui::Context) -> Limits {
    ctx.data(|data| data.get_temp(egui::Id::unique("work::Limits"))).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: Limits =
        Limits { stop_grace: Duration::from_millis(50), quit_grace: Duration::from_millis(100) };

    fn context() -> egui::Context {
        let ctx = egui::Context::default();
        set_limits(&ctx, LIMITS);
        ctx
    }

    fn start<T: Send + 'static>(
        deadline: Option<Duration>,
        body: impl FnOnce(&Job<T>) -> Result<(), String> + Send + 'static,
    ) -> Work<T> {
        Work::start(&context(), deadline, body)
    }

    fn spawn<T>(
        job: &Job<T>,
        program: &str,
        args: &[&str],
        stdin: Stdin,
    ) -> Result<Process, String> {
        job.spawn(command(program, args, Path::new("/")), stdin)
    }

    /// Runs `script` under `sh` with `stdin`.
    #[cfg(unix)]
    fn sh(deadline: Option<Duration>, stdin: Stdin, script: &'static str) -> Work<i32> {
        start(deadline, move |job| {
            let mut process = spawn(job, "sh", &["-c", script], stdin)?;
            for line in BufReader::new(process.stdout()?).lines() {
                if !job.send(line.map_err(|e| e.to_string())?.parse().unwrap_or(0)) {
                    break;
                }
            }
            process.wait()
        })
    }

    /// Collects from `work` until something arrives or until `work` ends when `ended`.
    fn until<T: Send + 'static>(work: &mut Work<T>, ended: bool) -> Vec<T> {
        let (start, mut items) = (Instant::now(), Vec::new());
        while start.elapsed() < Duration::from_secs(60) {
            items.extend(work.take());
            if ended && work.outcome().is_some() || !ended && !items.is_empty() {
                return items;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!("the work did not finish in time");
    }

    /// Whether `group` ends within half a minute.
    fn ends(group: Group) -> bool {
        let start = Instant::now();
        while group.alive() && start.elapsed() < Duration::from_secs(30) {
            thread::sleep(Duration::from_millis(5));
        }
        !group.alive()
    }

    #[test]
    #[cfg(unix)]
    fn a_process_past_its_deadline_times_out_with_its_whole_group() {
        let mut work =
            sh(Some(Duration::from_secs(2)), Stdin::Closed, "echo $$; sleep 100 & sleep 100");
        let group = Group::new(until(&mut work, false)[0]);
        assert!(group.alive());
        until(&mut work, true);
        assert_eq!(work.outcome(), Some(&Outcome::TimedOut));
        assert!(ends(group));
    }

    #[test]
    #[cfg(unix)]
    fn a_stream_never_read_fills_without_blocking_and_cancelling_ends_its_group() {
        let (sender, chunks) = mpsc::sync_channel(1);
        let mut work = sh(None, Stdin::Stream(chunks), "echo $$; sleep 100");
        let group = Group::new(until(&mut work, false)[0]);
        let start = Instant::now();
        assert!((0..8).any(|_| sender.try_send(vec![0; 65536]).is_err()));
        // A send that blocked would wait forever on the process that never reads.
        assert!(start.elapsed() < Duration::from_secs(10));
        work.cancel();
        assert_eq!(work.outcome(), Some(&Outcome::Cancelled));
        assert!(ends(group));
    }

    #[test]
    #[cfg(unix)]
    fn a_stream_reaches_a_process_that_reads_it() {
        let (sender, chunks) = mpsc::sync_channel(4);
        let mut work = sh(None, Stdin::Stream(chunks), "cat");
        sender.send(b"42\n".to_vec()).unwrap();
        drop(sender);
        assert_eq!(until(&mut work, true), [42]);
        assert_eq!(work.outcome(), Some(&Outcome::Done));
    }

    #[test]
    #[cfg(unix)]
    fn an_interrupt_reaches_a_process_that_goes_on_after_it() {
        let script = "trap 'echo 2' INT; echo 1; while kill -0 $PPID; do sleep 0.01; done";
        let mut work = sh(None, Stdin::Closed, script);
        assert_eq!(until(&mut work, false), [1]);
        work.interrupt();
        assert_eq!(until(&mut work, false), [2]);
        assert_eq!(work.outcome(), None);
        work.cancel();
    }

    #[test]
    #[cfg(unix)]
    fn a_test_process_that_exits_ends_the_groups_it_left() {
        const CHILD: &str = "EDITOR_TEST_LEFT_GROUP";
        if std::env::var_os(CHILD).is_some() {
            let mut work = sh(None, Stdin::Closed, "trap '' TERM; echo $$; sleep 100");
            println!("group={}", until(&mut work, false)[0]);
            std::mem::forget(work);
            return;
        }
        let name = "system::work::tests::a_test_process_that_exits_ends_the_groups_it_left";
        let out = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        let id = text.split("group=").nth(1).and_then(|rest| rest.lines().next());
        assert!(ends(Group::new(id.expect(&text).parse().unwrap())));
    }

    #[test]
    #[cfg(unix)]
    fn a_process_forked_while_its_group_is_killed_ends_too() {
        // The delays differ so that some round signals the group during the fork, which one signal misses.
        for round in 0..100 {
            let script = "trap '' TERM; echo $$; sleep 100";
            let mut child = command("sh", ["-c", script], Path::new("/")).spawn().unwrap();
            let group = group::adopt(&child).unwrap();
            let mut stdout = BufReader::new(child.stdout.take().unwrap());
            stdout.read_line(&mut String::new()).unwrap();
            thread::sleep(Duration::from_micros(round * 15));
            let reaper = thread::spawn(move || child.wait());
            group::terminate(std::slice::from_ref(&group), Duration::ZERO);
            reaper.join().unwrap().unwrap();
            let alive = group.alive();
            group::kill(&[group]);
            assert!(!alive, "a process outlived round {round}");
        }
    }

    #[test]
    fn a_missing_program_is_not_installed() {
        let mut work = start::<()>(None, |job| {
            spawn(job, "editor-no-such-program", &[], Stdin::Closed)?.wait()
        });
        until(&mut work, true);
        let failure = Outcome::Failed("`editor-no-such-program` is not installed".into());
        assert_eq!(work.outcome(), Some(&failure));
    }

    #[test]
    #[cfg(unix)]
    fn a_process_has_no_terminal_to_prompt_on() {
        let mut work = sh(Some(Duration::from_secs(2)), Stdin::Closed, "read line < /dev/tty");
        until(&mut work, true);
        let failure = match work.outcome() {
            Some(Outcome::Failed(why)) => why,
            outcome => panic!("{outcome:?}"),
        };
        assert!(failure.contains("/dev/tty"), "{failure}");
    }

    #[test]
    #[cfg(unix)]
    fn stderr_keeps_its_last_bytes_and_ends_the_failure_with_its_last_line() {
        let script =
            "head -c 100000 /dev/zero | tr '\\0' x >&2; printf '\\n\\377 last\\n\\n' >&2; exit 3";
        let mut work = start(None, move |job| {
            let process = spawn(job, "sh", &["-c", script], Stdin::Closed)?;
            let tail = process.tail.clone();
            let failure = process.wait();
            job.send((lock(&tail).len(), failure));
            Ok(())
        });
        let failures = until(&mut work, true);
        assert_eq!(failures, [(STDERR_TAIL, Err("`sh` exited with 3: \u{fffd} last".to_string()))]);
    }

    #[test]
    #[cfg(unix)]
    fn each_line_of_progress_on_stderr_is_passed_without_its_end() {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = lines.clone();
        let mut work = start(None, move |job| {
            let script = "printf 'one\\r\\n 5%%\\r10%%\\r\\n\\ntwo\\nthree' >&2";
            let command = super::command("sh", ["-c", script], Path::new("/"));
            let each = Box::new(move |line| lock(&sink).push(line));
            job.spawn_logged(command, Stdin::Closed, Some(each))?.wait()?;
            job.send(());
            Ok(())
        });
        until(&mut work, true);
        let start = Instant::now();
        while lock(&lines).len() < 6 && start.elapsed() < Duration::from_secs(10) {
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(*lock(&lines), ["one", " 5%", "10%", "", "two", "three"]);
    }

    #[test]
    fn a_job_without_a_process_sends_its_result_and_wakes_the_frame() {
        let (ctx, woken) = (context(), Arc::new(AtomicBool::new(false)));
        let wake = woken.clone();
        ctx.set_request_repaint_callback(move |_| wake.store(true, Ordering::SeqCst));
        let (go, wait) = mpsc::channel();
        let mut work = Work::start(&ctx, None, move |job| {
            wait.recv().unwrap();
            job.send(7);
            Ok(())
        });
        // The frame drains before the job sends and ends, then reads the outcome afterwards.
        assert!(work.take().is_empty());
        go.send(()).unwrap();
        while work.shared.outcome.get().is_none() {
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(work.outcome(), None);
        assert_eq!(work.take(), [7]);
        assert_eq!(work.outcome(), Some(&Outcome::Done));
        assert!(woken.load(Ordering::SeqCst));
    }

    #[test]
    fn a_job_that_panics_fails_with_the_message_and_wakes_the_frame() {
        struct Bomb;
        impl Drop for Bomb {
            fn drop(&mut self) {
                panic!("the payload was dropped");
            }
        }
        type Body = fn(&Job<()>) -> Result<(), String>;
        let bodies: [(Body, &str); 3] = [
            (|_| panic!("no rows"), "the task crashed: no rows"),
            (
                |job| panic!("cancelled is {}", job.cancelled()),
                "the task crashed: cancelled is false",
            ),
            (|_| std::panic::panic_any(Bomb), "the task crashed"),
        ];
        for (body, why) in bodies {
            let (ctx, (woken, wakes)) = (context(), mpsc::channel());
            ctx.set_request_repaint_callback(move |_| _ = woken.send(()));
            let mut work = Work::start(&ctx, None, body);
            // Nothing but the outcome wakes the frame, because the job has no deadline and sends nothing.
            wakes.recv_timeout(Duration::from_secs(30)).unwrap();
            work.take();
            assert_eq!(work.outcome(), Some(&Outcome::Failed(why.into())));
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_job_that_panics_delivers_what_it_sent_and_ends_its_process() {
        let mut work = start::<u32>(None, |job| {
            let process = spawn(job, "sleep", &["100"], Stdin::Closed)?;
            job.send(process.id());
            job.send(7);
            panic!("after sending");
        });
        let items = until(&mut work, true);
        let failure = Outcome::Failed("the task crashed: after sending".into());
        assert_eq!(work.outcome(), Some(&failure));
        assert_eq!(items[1..], [7]);
        assert!(ends(Group::new(libc::pid_t::try_from(items[0]).unwrap())));
    }

    #[test]
    fn work_started_in_a_viewport_wakes_that_viewport_and_not_root() {
        let ctx = context();
        let (woken, wakes) = mpsc::channel();
        ctx.set_request_repaint_callback(move |info| _ = woken.send(info.viewport_id));
        let other = egui::ViewportId::from_hash_of("other");
        let mut input = egui::RawInput { viewport_id: other, ..Default::default() };
        input.viewports.insert(other, egui::ViewportInfo::default());
        let mut work = None;
        _ = ctx.run_ui(input, |ui| {
            work = Some(Work::start(ui.ctx(), None, |job: &Job<u8>| {
                job.send(1);
                Ok(())
            }));
        });
        while work.as_mut().unwrap().wait(Duration::from_secs(10)).is_none() {}
        let woken: Vec<_> = wakes.try_iter().collect();
        assert!(woken.contains(&other) && !woken.contains(&egui::ViewportId::ROOT), "{woken:?}");
    }

    #[test]
    fn work_that_moves_to_another_viewport_wakes_only_that_viewport() {
        let ctx = context();
        let (woken, wakes) = mpsc::channel();
        let (go, wait) = mpsc::channel::<()>();
        let mut work = Work::start(&ctx, None, move |job: &Job<u8>| {
            wait.recv().map_err(|e| e.to_string())?;
            job.send(1);
            Ok(())
        });
        let other = egui::ViewportId::from_hash_of("other");
        let mut input = egui::RawInput { viewport_id: other, ..Default::default() };
        input.viewports.insert(other, egui::ViewportInfo::default());
        // A new viewport asks for its first frames itself, and egui reports no wake while a frame is due.
        for _ in 0..4 {
            _ = ctx.run_ui(input.clone(), |ui| work.wake_for(Waker::new(ui.ctx())));
        }
        ctx.set_request_repaint_callback(move |info| _ = woken.send(info.viewport_id));
        go.send(()).unwrap();
        assert_eq!(work.wait(Duration::from_secs(10)), Some(1));
        let woken = wakes.recv_timeout(Duration::from_secs(10));
        assert_eq!(woken, Ok(other));
    }

    #[test]
    fn work_with_a_deadline_is_running_until_it_has_woken_the_frame() {
        let ctx = context();
        let (woken, wakes) = mpsc::channel();
        ctx.set_request_repaint_callback(move |info| {
            if info.delay.is_zero() {
                let _ = woken.send(());
            }
        });
        let start = |deadline| {
            let (finish, finished) = mpsc::channel::<()>();
            let body = move |_: &Job<()>| finished.recv().map_err(|e| e.to_string());
            (finish, Work::start(&ctx, deadline, body))
        };
        let _endless = start(None);
        assert_eq!(testing::running(&ctx), 0);
        let (finish, _work) = start(Some(Duration::from_secs(60)));
        assert_eq!(testing::running(&ctx), 1);
        assert!(wakes.try_recv().is_err());
        finish.send(()).unwrap();
        while testing::running(&ctx) > 0 {
            thread::sleep(Duration::from_millis(1));
        }
        assert!(wakes.try_recv().is_ok());
    }

    #[test]
    fn a_line_that_is_not_utf8_is_followed_by_the_lines_after_it() {
        let mut found = Vec::new();
        lines(&b"a\xff\r\nb\nc"[..], |line| {
            found.push(line);
            true
        })
        .unwrap();
        assert_eq!(found, ["a\u{fffd}", "b", "c"]);
    }

    #[test]
    #[cfg(unix)]
    fn end_all_ends_every_group_within_its_grace() {
        if !testing::isolated("system::work::tests::end_all_ends_every_group_within_its_grace") {
            return;
        }
        let mut gentle = sh(None, Stdin::Closed, "echo $$; sleep 100");
        let mut stubborn = sh(None, Stdin::Closed, "trap '' TERM; echo $$; sleep 100");
        let groups = [until(&mut gentle, false)[0], until(&mut stubborn, false)[0]].map(Group::new);
        let start = Instant::now();
        end_all(LIMITS.quit_grace);
        // The groups sleep for 100 s, so a quit that waited for them would pass this bound by far.
        assert!(start.elapsed() < Duration::from_secs(10));
        assert!(groups.into_iter().all(ends));
    }

    #[test]
    #[cfg(unix)]
    fn end_all_ends_a_group_that_is_still_starting() {
        if !testing::isolated("system::work::tests::end_all_ends_a_group_that_is_still_starting") {
            return;
        }
        let (mut forked, signal) = std::io::pipe().unwrap();
        let _work = start::<()>(None, move |job| {
            let fd = std::os::fd::AsRawFd::as_raw_fd(&signal);
            let mut command = command("sleep", ["100"], Path::new("/"));
            // SAFETY: the closure runs in the child between `fork` and `exec` and calls only `getpid`, `write` and
            // `sleep`, which are async-signal-safe and allocate nothing.
            unsafe {
                std::os::unix::process::CommandExt::pre_exec(&mut command, move || {
                    libc::write(fd, libc::getpid().to_ne_bytes().as_ptr().cast(), 4);
                    libc::sleep(2);
                    Ok(())
                });
            }
            job.spawn(command, Stdin::Closed)?.wait()
        });
        let mut group = [0; 4];
        forked.read_exact(&mut group).unwrap();
        end_all(LIMITS.quit_grace);
        assert!(ends(Group::new(libc::pid_t::from_ne_bytes(group))));
    }

    /// Starts `cmd` on `script` and returns the work and the group once the process has started.
    #[cfg(windows)]
    fn cmd(script: &'static str) -> (Work<()>, Group) {
        let mut work = start(None, move |job| {
            let process = spawn(job, "cmd", &["/c", script], Stdin::Closed)?;
            job.send(());
            process.wait()
        });
        until(&mut work, false);
        let group = lock(&work.shared.groups)[0].clone();
        (work, group)
    }

    /// Whether `group` reaches `count` live processes within half a minute.
    #[cfg(windows)]
    fn reaches(group: &Group, count: u32) -> bool {
        let start = Instant::now();
        while group.processes() < count && start.elapsed() < Duration::from_secs(30) {
            thread::sleep(Duration::from_millis(5));
        }
        group.processes() >= count
    }

    #[test]
    #[cfg(windows)]
    fn cancelling_ends_the_whole_tree_of_a_process() {
        let script = "start /b ping -n 100 127.0.0.1 >nul & ping -n 100 127.0.0.1 >nul";
        let (mut work, group) = cmd(script);
        assert!(reaches(&group, 3));
        work.cancel();
        assert_eq!(work.outcome(), Some(&Outcome::Cancelled));
        assert!(ends(group));
    }

    #[test]
    #[cfg(windows)]
    fn an_interrupt_ends_a_process_at_once_on_windows() {
        let (mut work, group) = cmd("ping -n 100 127.0.0.1 >nul");
        work.interrupt();
        assert!(ends(group));
        until(&mut work, true);
        let outcome = work.outcome();
        assert!(matches!(outcome, Some(Outcome::Failed(_))), "{outcome:?}");
    }

    #[test]
    #[cfg(windows)]
    fn end_all_ends_every_child_and_its_descendants() {
        if !testing::isolated("system::work::tests::end_all_ends_every_child_and_its_descendants") {
            return;
        }
        let (_first, first) =
            cmd("start /b ping -n 100 127.0.0.1 >nul & ping -n 100 127.0.0.1 >nul");
        let (_second, second) = cmd("ping -n 100 127.0.0.1 >nul");
        assert!(reaches(&first, 3) && reaches(&second, 2));
        let start = Instant::now();
        end_all(LIMITS.quit_grace);
        assert!(start.elapsed() < Duration::from_secs(10));
        assert!([first, second].into_iter().all(ends));
    }
}
