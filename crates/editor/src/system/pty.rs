//! A pseudo-terminal and the job that reads what its child process prints.

use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

use crate::system::work::{self, Job, Stdin, Work};

/// The most bytes that one read of the pty takes.
const CHUNK: usize = 64 << 10;

/// Whether a new build can go on reading a shell of this one.
pub(crate) const OUTLIVES_RESTART: bool = true;

/// Whether this system has ptys.
pub(crate) fn available() -> bool {
    true
}

/// How often the reader checks whether the child has exited while the pty stays open.
///
/// The pty stays open after the shell exits while a job that the shell left in the background still runs.
const POLL: Duration = Duration::from_millis(50);

/// A message from the job of a pty to the frame.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Output {
    /// The child started with this id.
    ///
    /// The id also names the child's session and group.
    Started(u32),
    Bytes(Vec<u8>),
    /// The child exited with a code, or none where a signal ended it.
    Exited(Option<i32>),
}

/// The size of a pty in cells, and of a cell in pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Size {
    pub(crate) cols: u16,
    pub(crate) rows: u16,
    pub(crate) cell: (u16, u16),
}

/// The processes of a group and the time that they have spent on the processor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Usage {
    /// The ids of the processes, in order.
    pub(crate) ids: Vec<u32>,
    pub(crate) processor: Duration,
}

/// A pty with its child and the job that reads the child's output.
pub(crate) struct Pty {
    master: OwnedFd,
    work: Work<Output>,
    writer: Sender<Vec<u8>>,
    /// The id of the child after the job starts the child.
    child: Option<u32>,
    /// Whether the job stops reading and lets the child go on.
    detach: Arc<AtomicBool>,
}

impl Pty {
    /// Starts `command` on a new pty of `size`.
    ///
    /// The command is built by [`work::terminal`], so the child takes the pty as its controlling terminal.
    pub(crate) fn start(
        ctx: &egui::Context,
        mut command: Command,
        size: Size,
    ) -> Result<Pty, String> {
        let (master, slave) = open(size).map_err(|e| format!("A terminal could not open: {e}"))?;
        let copy = |fd: &OwnedFd| fd.try_clone().map_err(|e| e.to_string());
        command.stdin(Stdio::from(copy(&slave)?));
        command.stdout(Stdio::from(copy(&slave)?));
        command.stderr(Stdio::from(slave));
        let reader = copy(&master)?;
        let detach = Arc::new(AtomicBool::new(false));
        let detaching = Arc::clone(&detach);
        let work = Work::start(ctx, None, move |job| {
            let process = job.spawn(command, Stdin::FromCommand)?;
            // The `Command` that held the far side is gone, so the far side closes once the child and its children
            // close it.
            job.send(Output::Started(process.id()));
            let (exited, status) = mpsc::channel();
            std::thread::spawn(move || _ = exited.send(process.status()));
            let exited = || {
                let status = status.try_recv().ok()?;
                Some(status.ok().and_then(|status| status.code()))
            };
            read(job, reader, exited, &detaching);
            Ok(())
        });
        Pty::with(master, work, detach)
    }

    /// Reads the pty `master` of the process `child` that another editor started.
    ///
    /// The exit code of a process that another editor started is not known.
    pub(crate) fn adopt(ctx: &egui::Context, master: OwnedFd, child: u32) -> Result<Pty, String> {
        let reader = master.try_clone().map_err(|e| e.to_string())?;
        let detach = Arc::new(AtomicBool::new(false));
        let detaching = Arc::clone(&detach);
        let work = Work::start(ctx, None, move |job| {
            job.adopt(child);
            job.send(Output::Started(child));
            let exited = || (!alive(child)).then_some(None);
            read(job, reader, exited, &detaching);
            Ok(())
        });
        Pty::with(master, work, detach)
    }

    fn with(master: OwnedFd, work: Work<Output>, detach: Arc<AtomicBool>) -> Result<Pty, String> {
        let writer = master.try_clone().map_err(|e| e.to_string())?;
        let (sender, written) = mpsc::channel::<Vec<u8>>();
        std::thread::spawn(move || {
            let mut file = std::fs::File::from(writer);
            while let Ok(bytes) = written.recv() {
                if file.write_all(&bytes).is_err() {
                    break;
                }
            }
        });
        Ok(Pty { master, work, writer: sender, child: None, detach })
    }

    /// Stops reading while the child goes on, so that another editor can adopt the pty.
    ///
    /// Gives the output that the job read before the stop. The child is none where the child has exited.
    pub(crate) fn detach(&mut self, limit: Duration) -> (Vec<Output>, Option<(RawFd, u32)>) {
        self.stop_reading();
        let until = Instant::now() + limit;
        let mut outputs = Vec::new();
        loop {
            outputs.extend(self.take());
            if self.work.outcome().is_some() || Instant::now() >= until {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        let exited = outputs.iter().any(|output| matches!(output, Output::Exited(_)));
        let stopped = self.work.outcome().is_some();
        let child = self.child.filter(|_| stopped && !exited);
        (outputs, child.map(|child| (self.master.as_raw_fd(), child)))
    }

    /// Stops the job at its next poll, and does not wait for the stop as [`Pty::detach`] does.
    pub(crate) fn stop_reading(&self) {
        self.detach.store(true, Ordering::Release);
    }

    /// Whether [`Pty::detach`] stopped the reading.
    pub(crate) fn detached(&self) -> bool {
        self.detach.load(Ordering::Acquire)
    }

    /// Reads the pty again after a [`Pty::detach`] whose handover failed.
    pub(crate) fn resume(self, ctx: &egui::Context) -> Result<Pty, String> {
        let child = self.child.ok_or("The shell has no process")?;
        let master = self.master.try_clone().map_err(|e| e.to_string())?;
        Pty::adopt(ctx, master, child)
    }

    /// Wakes the window of `waker` with what the child prints from now on.
    pub(crate) fn wake_for(&self, waker: work::Waker) {
        self.work.wake_for(waker);
    }

    /// Takes what the job sent since the last call.
    pub(crate) fn take(&mut self) -> Vec<Output> {
        let outputs = self.work.take();
        for output in &outputs {
            if let Output::Started(id) = output {
                self.child = Some(*id);
            }
        }
        outputs
    }

    /// Reads why the child could not start.
    ///
    /// It is none until a [`Pty::take`] after the failure.
    pub(crate) fn failure(&self) -> Option<String> {
        let outcome = self.work.outcome()?;
        matches!(outcome, work::Outcome::Failed(_)).then(|| outcome.why())
    }

    /// Writes `bytes` to the child off the frame.
    ///
    /// A child that reads nothing fills the pty, and a write on the frame would then block it.
    pub(crate) fn write(&self, bytes: Vec<u8>) {
        if !bytes.is_empty() {
            _ = self.writer.send(bytes);
        }
    }

    pub(crate) fn resize(&self, size: Size) {
        let size = winsize(size);
        // SAFETY: `TIOCSWINSZ` reads the `winsize` that the pointer names, which lives through the call.
        unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &size) };
    }

    /// Looks up the pty's foreground group unless the child's own group is in the foreground.
    ///
    /// A shell runs each command in a group of its own, so the group is the command that runs now.
    pub(crate) fn foreground(&self) -> Option<u32> {
        let child = self.child?;
        // SAFETY: `tcgetpgrp` takes a plain file descriptor and has no memory to misuse.
        let group = unsafe { libc::tcgetpgrp(self.master.as_raw_fd()) };
        let group = u32::try_from(group).ok()?;
        (group != child).then_some(group)
    }

    /// Looks up the program that the process `id` runs.
    pub(crate) fn name(id: u32) -> Option<String> {
        name(id)
    }

    /// Lists the program that the process `id` runs and then its arguments.
    pub(crate) fn arguments(id: u32) -> Option<Vec<String>> {
        arguments(id)
    }

    /// Reads the processes of the group `group` and their time on the processor.
    ///
    /// Linux keeps these in files, so a caller runs this off the frame.
    pub(crate) fn usage(group: u32) -> Option<Usage> {
        usage(group)
    }

    /// Counts the processes of the foreground group `group`.
    ///
    /// On Linux it counts the shell's children in the group, which are each process of a pipeline.
    pub(crate) fn group_size(&self, group: u32) -> Option<usize> {
        group_size(group, self.child?)
    }

    /// Sends `SIGWINCH` to the app in the foreground, so that the app draws the screen again.
    pub(crate) fn redraw(&self) {
        // SAFETY: `tcgetpgrp` and `killpg` take plain integers and have no memory to misuse.
        unsafe {
            let group = libc::tcgetpgrp(self.master.as_raw_fd());
            if group > 0 {
                libc::killpg(group, libc::SIGWINCH);
            }
        }
    }

    /// Sends `SIGTERM` to the group `group` of a command.
    ///
    /// The terminal stays open, so the command can still print before it ends.
    pub(crate) fn terminate(group: u32) {
        if let Ok(group) = libc::pid_t::try_from(group) {
            // SAFETY: `killpg` takes plain integers and has no memory to misuse.
            unsafe { libc::killpg(group, libc::SIGTERM) };
        }
    }

    /// Stops the child and the command in the foreground.
    ///
    /// The hangup has a shell write its history and end its jobs. A shell at a prompt ignores `SIGTERM`.
    pub(crate) fn stop(&mut self) {
        // Another editor has the child of a detached pty.
        if !self.detached() {
            let group = self.foreground();
            self.work.hang_up();
            // The command is adopted after the hangup, so that the command is sent `SIGTERM` too.
            if let Some(group) = group {
                self.work.adopt(group);
            }
        }
        self.work.cancel();
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Sends what the pty `reader` gives until the child exits.
///
/// The job also stops once cancelled or once `detach` is set. `exited` gives the child's exit code once the child has exited. A detach lets go of the child's group, so that the
/// group outlives the job.
fn read(
    job: &Job<Output>,
    reader: OwnedFd,
    mut exited: impl FnMut() -> Option<Option<i32>>,
    detach: &AtomicBool,
) {
    let mut file = std::fs::File::from(reader);
    let mut buffer = vec![0; CHUNK];
    let mut code = None;
    while !job.cancelled() {
        if detach.load(Ordering::Acquire) {
            return job.release();
        }
        if code.is_none() {
            code = exited();
        }
        // Once the child has exited, what is left in the pty is read, and the job ends.
        let wait = if code.is_some() { Duration::ZERO } else { POLL };
        if !readable(&file, wait) {
            if code.is_some() {
                break;
            }
            continue;
        }
        match file.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(read) => _ = job.send(Output::Bytes(buffer[..read].to_vec())),
        }
    }
    let until = Instant::now() + Duration::from_secs(1);
    while code.is_none() && Instant::now() < until {
        code = exited();
        std::thread::sleep(Duration::from_millis(5));
    }
    job.send(Output::Exited(code.flatten()));
}

/// Whether the process `id` still runs.
fn alive(id: u32) -> bool {
    let Ok(id) = libc::pid_t::try_from(id) else { return false };
    // SAFETY: `kill` with signal 0 only checks that the process exists and has no memory to misuse.
    unsafe { libc::kill(id, 0) == 0 }
}

/// Claims the pty `fd` that this editor inherited at a restart, and closes `fd` in the programs that it starts.
///
/// Gives none where `fd` is not an open terminal. Each `fd` is claimed at most once.
pub(crate) fn claim(fd: RawFd) -> Option<OwnedFd> {
    // SAFETY: `fcntl` and `isatty` take plain integers and have no memory to misuse.
    let open =
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) != -1 && libc::isatty(fd) == 1 };
    // SAFETY: only this editor inherited `fd` from the restart that started this editor, and the caller claims `fd` once.
    open.then(|| unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Has `command` inherit the ptys of `fds`.
///
/// The ptys stay closed in every other program that this editor starts.
pub(crate) fn hand_down(command: &mut Command, fds: Vec<RawFd>) {
    use std::os::unix::process::CommandExt as _;
    if fds.is_empty() {
        return;
    }
    // SAFETY: the closure runs in the child between `fork` and `exec` and calls only `fcntl`, which is
    // async-signal-safe and allocates nothing.
    unsafe {
        command.pre_exec(move || {
            for &fd in &fds {
                if libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
}

/// Opens a pty of `size`, and returns the editor's side and the child's side.
fn open(size: Size) -> std::io::Result<(OwnedFd, OwnedFd)> {
    let (mut master, mut slave) = (-1, -1);
    let mut size = winsize(size);
    // SAFETY: `openpty` writes two descriptors to the pointers, and reads the `winsize`, all of which live through the
    // call. A null name and settings leave the defaults.
    let opened = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::from_mut(&mut size),
        )
    };
    if opened == -1 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `openpty` succeeded, so each descriptor is open and owned by no one else.
    let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
    for fd in [&master, &slave] {
        // SAFETY: `fcntl` with `F_SETFD` takes plain integers and has no memory to misuse.
        unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    Ok((master, slave))
}

fn winsize(size: Size) -> libc::winsize {
    libc::winsize {
        ws_row: size.rows,
        ws_col: size.cols,
        ws_xpixel: size.cols.saturating_mul(size.cell.0),
        ws_ypixel: size.rows.saturating_mul(size.cell.1),
    }
}

/// Whether `file` has bytes to read or closes within `wait`.
fn readable(file: &std::fs::File, wait: Duration) -> bool {
    let mut poll = libc::pollfd { fd: file.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    let wait = libc::c_int::try_from(wait.as_millis()).unwrap_or(libc::c_int::MAX);
    // SAFETY: `poll` reads and writes the one `pollfd` that the pointer names, which lives through the call.
    let ready = unsafe { libc::poll(&mut poll, 1, wait) };
    ready > 0
}

#[cfg(target_os = "macos")]
fn name(id: u32) -> Option<String> {
    let mut buffer = [0u8; 256];
    let id = libc::c_int::try_from(id).ok()?;
    // SAFETY: `proc_name` writes at most the length given into the buffer, which lives through the call.
    let length = unsafe { libc::proc_name(id, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    let length = usize::try_from(length).ok().filter(|&length| length > 0)?;
    Some(String::from_utf8_lossy(&buffer[..length]).into_owned())
}

#[cfg(not(target_os = "macos"))]
fn name(id: u32) -> Option<String> {
    let name = std::fs::read_to_string(format!("/proc/{id}/comm")).ok()?;
    Some(name.trim_end().to_string()).filter(|name| !name.is_empty())
}

#[cfg(target_os = "macos")]
fn arguments(id: u32) -> Option<Vec<String>> {
    let mut query = [libc::CTL_KERN, libc::KERN_PROCARGS2, libc::c_int::try_from(id).ok()?];
    let mut size: libc::size_t = 0;
    let null = std::ptr::null_mut();
    // SAFETY: with a null buffer `sysctl` only writes the size that it needs into `size`, which lives through the call.
    if unsafe { libc::sysctl(query.as_mut_ptr(), 3, null, &mut size, null, 0) } != 0 {
        return None;
    }
    let mut buffer = vec![0u8; size];
    // SAFETY: `sysctl` writes at most `size` bytes into the buffer, which lives through the call.
    let read = unsafe {
        libc::sysctl(query.as_mut_ptr(), 3, buffer.as_mut_ptr().cast(), &mut size, null, 0)
    };
    if read != 0 {
        return None;
    }
    buffer.truncate(size);
    // The buffer holds the count of arguments, the program's path and the NULs that pad it, and then the arguments.
    let count = usize::try_from(i32::from_ne_bytes(buffer.get(..4)?.try_into().ok()?)).ok()?;
    let rest = &buffer[4..];
    let path_end = rest.iter().position(|&byte| byte == 0)?;
    let start = path_end + rest[path_end..].iter().position(|&byte| byte != 0)?;
    let arguments = rest[start..].split(|&byte| byte == 0).take(count);
    let arguments: Vec<String> =
        arguments.map(|argument| String::from_utf8_lossy(argument).into_owned()).collect();
    (arguments.len() == count).then_some(arguments)
}

#[cfg(not(target_os = "macos"))]
fn arguments(id: u32) -> Option<Vec<String>> {
    let line = std::fs::read(format!("/proc/{id}/cmdline")).ok()?;
    // A process that has exited, or a thread of the kernel, has an empty line.
    let line = line.strip_suffix(&[0]).unwrap_or(&line);
    if line.is_empty() {
        return None;
    }
    Some(
        line.split(|&byte| byte == 0)
            .map(|argument| String::from_utf8_lossy(argument).into_owned())
            .collect(),
    )
}

#[cfg(target_os = "macos")]
fn group_size(group: u32, _: u32) -> Option<usize> {
    // `PROC_PGRP_ONLY` of `<sys/proc_info.h>`, which `libc` does not declare.
    const PROC_PGRP_ONLY: u32 = 2;
    // A second id is enough to tell that the group is not alone.
    let mut ids = [0 as libc::pid_t; 4];
    let size = libc::c_int::try_from(size_of_val(&ids)).ok()?;
    // SAFETY: `proc_listpids` writes at most `size` bytes into `ids`, which lives through the call.
    let bytes =
        unsafe { libc::proc_listpids(PROC_PGRP_ONLY, group, ids.as_mut_ptr().cast(), size) };
    Some(usize::try_from(bytes).ok()? / size_of::<libc::pid_t>())
}

#[cfg(target_os = "macos")]
fn usage(group: u32) -> Option<Usage> {
    // `PROC_PGRP_ONLY` of `<sys/proc_info.h>`, which `libc` does not declare.
    const PROC_PGRP_ONLY: u32 = 2;
    let mut ids = [0 as libc::pid_t; 256];
    let size = libc::c_int::try_from(size_of_val(&ids)).ok()?;
    // SAFETY: `proc_listpids` writes at most `size` bytes into `ids`, which lives through the call.
    let bytes =
        unsafe { libc::proc_listpids(PROC_PGRP_ONLY, group, ids.as_mut_ptr().cast(), size) };
    let count = usize::try_from(bytes).ok()? / size_of::<libc::pid_t>();
    let mut ids: Vec<u32> = ids[..count].iter().filter_map(|&id| u32::try_from(id).ok()).collect();
    ids.sort_unstable();
    let mut ticks = 0u64;
    for &id in &ids {
        let mut info = std::mem::MaybeUninit::<libc::rusage_info_v0>::zeroed();
        let pid = libc::c_int::try_from(id).ok()?;
        // SAFETY: `proc_pid_rusage` writes one `rusage_info_v0` of the flavor given into `info`, which lives through
        // the call.
        let read =
            unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V0, info.as_mut_ptr().cast()) };
        if read == 0 {
            // SAFETY: `proc_pid_rusage` filled `info` because it returned 0.
            let info = unsafe { info.assume_init() };
            ticks = ticks.saturating_add(info.ri_user_time).saturating_add(info.ri_system_time);
        }
    }
    Some(Usage { ids, processor: mach_duration(ticks)? })
}

/// Turns the `ticks` of the Mach clock into a duration.
///
/// `rusage_info_v0` counts its times in these ticks.
///
/// `libc` deprecates the time base in favor of the `mach2` crate, which this one call does not warrant.
#[cfg(target_os = "macos")]
#[allow(deprecated)]
fn mach_duration(ticks: u64) -> Option<Duration> {
    let mut base = libc::mach_timebase_info { numer: 0, denom: 0 };
    // SAFETY: `mach_timebase_info` writes one `mach_timebase_info` into `base`, which lives through the call.
    let read = unsafe { libc::mach_timebase_info(&mut base) };
    if read != 0 || base.denom == 0 {
        return None;
    }
    let nanos = u128::from(ticks) * u128::from(base.numer) / u128::from(base.denom);
    Some(Duration::from_nanos(u64::try_from(nanos).ok()?))
}

#[cfg(not(target_os = "macos"))]
fn usage(group: u32) -> Option<Usage> {
    // SAFETY: `sysconf` takes a plain integer and has no memory to misuse.
    let hertz = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) })
        .ok()
        .filter(|&hertz| hertz > 0)?;
    let (mut ids, mut ticks) = (Vec::new(), 0u64);
    for entry in std::fs::read_dir("/proc").ok()?.flatten() {
        let Some(id) = entry.file_name().to_str().and_then(|name| name.parse::<u32>().ok()) else {
            continue;
        };
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{id}/stat")) else { continue };
        // The program's name is in parentheses and may hold spaces, so the fields count from the last parenthesis.
        let Some((_, fields)) = stat.rsplit_once(')') else { continue };
        let fields: Vec<&str> = fields.split_whitespace().collect();
        if fields.get(2).and_then(|field| field.parse::<u32>().ok()) != Some(group) {
            continue;
        }
        let time =
            |at: usize| fields.get(at).and_then(|field| field.parse::<u64>().ok()).unwrap_or(0);
        ids.push(id);
        ticks = ticks.saturating_add(time(11)).saturating_add(time(12));
    }
    ids.sort_unstable();
    Some(Usage {
        ids,
        processor: Duration::from_nanos(ticks.saturating_mul(1_000_000_000) / hertz),
    })
}

#[cfg(not(target_os = "macos"))]
fn group_size(group: u32, shell: u32) -> Option<usize> {
    let children = std::fs::read_to_string(format!("/proc/{shell}/task/{shell}/children")).ok()?;
    Some(children.split_whitespace().filter(|id| process_group(id) == Some(group)).count())
}

/// Reads the group of the process `id` from its `stat`.
#[cfg(not(target_os = "macos"))]
fn process_group(id: &str) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{id}/stat")).ok()?;
    // The program's name is in parentheses and may hold spaces, so the fields count from the last parenthesis.
    stat.rsplit_once(')')?.1.split_whitespace().nth(2)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::folder;

    /// Runs `script` in `/bin/sh` on a pty and returns the script's output and exit code.
    ///
    /// The `input` is written once the shell starts.
    fn run(name: &str, script: &str, input: &[u8]) -> (String, Option<i32>) {
        let folder = folder(name, &[]);
        let mut command = work::terminal("/bin/sh", ["-c", script], &folder);
        command.env_clear().env("PATH", "/bin:/usr/bin");
        let size = Size { cols: 33, rows: 7, cell: (8, 16) };
        let mut pty = Pty::start(&egui::Context::default(), command, size).unwrap();
        pty.write(input.to_vec());
        let (mut printed, mut code, until) = (Vec::new(), None, std::time::Instant::now());
        while code.is_none() && until.elapsed() < Duration::from_secs(10) {
            for output in pty.take() {
                match output {
                    Output::Bytes(bytes) => printed.extend(bytes),
                    Output::Exited(exited) => code = Some(exited),
                    Output::Started(_) => {}
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        (String::from_utf8_lossy(&printed).into_owned(), code.flatten())
    }

    #[test]
    fn the_arguments_of_a_process_are_its_program_and_each_argument() {
        let mut child = Command::new("tail").args(["-f", "/dev/null"]).spawn().unwrap();
        let expected = Some(vec!["tail".to_string(), "-f".into(), "/dev/null".into()]);
        // The child reads as the test's own program until it starts `tail`.
        let start = Instant::now();
        let mut arguments = Pty::arguments(child.id());
        while arguments != expected && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
            arguments = Pty::arguments(child.id());
        }
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(arguments, expected);
    }

    #[test]
    fn a_stop_hangs_up_the_shell_and_kills_a_command_that_ignores_every_signal() {
        let folder = folder("pty-stop", &[]);
        let mut command = work::terminal("/bin/bash", ["--norc", "--noprofile", "-i"], &folder);
        command.env_clear().env("PATH", "/bin:/usr/bin").env("HOME", &folder);
        let ctx = egui::Context::default();
        let grace = Duration::from_millis(300);
        work::set_limits(&ctx, work::Limits { stop_grace: grace, ..work::Limits::default() });
        let size = Size { cols: 80, rows: 7, cell: (8, 16) };
        let mut pty = Pty::start(&ctx, command, size).unwrap();
        let script = "(trap '' TERM HUP; echo > ready; while kill -0 $PPID; do sleep 0.05; done)";
        pty.write(format!("trap 'echo > hung; exit' HUP\n{script}\n").into_bytes());
        let soon = |done: &mut dyn FnMut() -> bool| {
            let start = Instant::now();
            while !done() {
                assert!(start.elapsed() < Duration::from_secs(10), "it took too long");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        soon(&mut || {
            pty.take();
            folder.join("ready").exists() && pty.foreground().is_some()
        });
        let group = pty.foreground().unwrap();
        drop(pty);
        soon(&mut || !alive(group));
        // The hangup leaves a shell at its prompt the time to write its history.
        let folder = crate::testing::folder("pty-hangup", &[]);
        let mut command = work::terminal("/bin/bash", ["--norc", "--noprofile", "-i"], &folder);
        command.env_clear().env("PATH", "/bin:/usr/bin").env("HOME", &folder).env("PS1", "next: ");
        let mut pty = Pty::start(&ctx, command, size).unwrap();
        pty.write(b"cd .\n".to_vec());
        let mut printed = Vec::new();
        soon(&mut || {
            for output in pty.take() {
                if let Output::Bytes(bytes) = output {
                    printed.extend(bytes);
                }
            }
            String::from_utf8_lossy(&printed).matches("next: ").count() == 2
        });
        drop(pty);
        soon(&mut || folder.join(".bash_history").exists());
    }

    #[test]
    fn a_child_sees_a_terminal_of_the_size_given() {
        let (printed, code) = run("size", "test -t 0 && stty size; exit 3", b"");
        assert!(printed.contains("7 33"), "{printed:?}");
        assert_eq!(code, Some(3));
    }

    #[test]
    fn a_child_reads_what_is_written() {
        let (printed, code) = run("echo", "read line; echo \"got $line\"", b"hello\n");
        assert!(printed.contains("got hello"), "{printed:?}");
        assert_eq!(code, Some(0));
    }

    #[test]
    fn a_pty_handed_down_stays_open_in_that_program_alone() {
        let size = Size { cols: 33, rows: 7, cell: (8, 16) };
        let (master, _slave) = open(size).unwrap();
        let fd = master.as_raw_fd();
        let folder = folder("hand-down", &[]);
        let output = |inherits: bool| {
            let script = format!("test -t {fd} && echo open || echo closed");
            let mut command = Command::new("/bin/sh");
            command.args(["-c", &script]).current_dir(&folder).env_clear();
            if inherits {
                hand_down(&mut command, vec![fd]);
            }
            String::from_utf8(command.output().unwrap().stdout).unwrap()
        };
        assert_eq!((output(true).trim(), output(false).trim()), ("open", "closed"));
    }

    #[test]
    fn only_an_open_terminal_is_claimed() {
        let file = std::fs::File::open("/dev/null").unwrap();
        assert!(claim(file.as_raw_fd()).is_none());
        assert!(claim(-1).is_none());
    }

    #[test]
    fn the_job_ends_while_a_background_child_holds_the_pty() {
        let (printed, code) = run("background", "sleep 30 & echo started", b"");
        assert!(printed.contains("started"), "{printed:?}");
        assert_eq!(code, Some(0));
    }
}
