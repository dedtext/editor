//! The process groups that children lead from sessions of their own.

use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command, ExitStatus};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

/// How long [`kill`] waits for groups to end.
const KILL_LIMIT: Duration = Duration::from_secs(1);

/// The process group that a child leads. The group's id is the child's process id.
#[derive(Clone, Debug)]
pub(crate) struct Group {
    id: libc::pid_t,
    /// Whether the group was sent `SIGHUP`. The clones of a group share it.
    hung_up: Arc<AtomicBool>,
}

impl PartialEq for Group {
    fn eq(&self, other: &Group) -> bool {
        self.id == other.id
    }
}

impl Group {
    pub(crate) fn new(id: libc::pid_t) -> Group {
        Group { id, hung_up: Arc::default() }
    }

    /// Whether any process of the group is still alive.
    pub(crate) fn alive(&self) -> bool {
        // SAFETY: `killpg` with signal 0 only checks that the group exists and has no memory to misuse.
        unsafe { libc::killpg(self.id, 0) == 0 }
    }

    /// Sends `SIGINT` to the group and lets it go on.
    pub(crate) fn interrupt(&self) {
        self.signal(libc::SIGINT);
    }

    /// Sends `SIGHUP` to the group.
    pub(crate) fn hang_up(&self) {
        self.hung_up.store(true, Ordering::SeqCst);
        self.signal(libc::SIGHUP);
    }

    fn signal(&self, signal: libc::c_int) {
        if self.alive() {
            // SAFETY: `killpg` takes plain integers and has no memory to misuse.
            unsafe { libc::killpg(self.id, signal) };
        }
    }
}

/// Makes `command` start its process in a session of its own. The process leads the group of that session.
pub(crate) fn prepare(command: &mut Command) {
    #[cfg(target_os = "macos")]
    ready_notify();
    // SAFETY: the closure runs in the child between `fork` and `exec` and calls only `setsid`, which is
    // async-signal-safe and allocates nothing.
    unsafe {
        command.pre_exec(|| match libc::setsid() {
            -1 => Err(std::io::Error::last_os_error()),
            _ => Ok(()),
        });
    }
}

/// Makes `command` start in a session of its own, as [`prepare`] does, and take its stdin as the session's
/// controlling terminal.
pub(crate) fn prepare_terminal(command: &mut Command) {
    #[cfg(target_os = "macos")]
    ready_notify();
    // SAFETY: the closure runs in the child between `fork` and `exec` and calls only `setsid` and `ioctl`, which are
    // async-signal-safe and allocate nothing.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// Finishes the setup of libnotify in this process, waiting for a thread that is setting it up.
///
/// A `pre_exec` closure makes `Command` fork, and the child of a fork reads libnotify's globals before it runs the
/// closure. The kernel ends that child with `SIGKILL` when another thread was setting them up at the fork.
#[cfg(target_os = "macos")]
fn ready_notify() {
    unsafe extern "C" {
        fn notify_is_valid_token(token: libc::c_int) -> bool;
    }
    static READY: std::sync::Once = std::sync::Once::new();
    // SAFETY: `notify_is_valid_token` takes a plain integer, and its first act is the setup of libnotify's globals.
    READY.call_once(|| _ = unsafe { notify_is_valid_token(0) });
}

/// Does nothing, because a process group outlives a crash of the editor on Unix.
pub(crate) fn contain() {}

/// Starts `command` apart from the editor's groups. On Unix every process outlives the editor already.
pub(crate) fn spawn_detached(command: &mut Command) -> std::io::Result<Child> {
    command.spawn()
}

/// Returns the group that `child` leads. The child leads a group because `prepare` gave it a session of its own.
pub(crate) fn adopt(child: &Child) -> std::io::Result<Group> {
    Ok(Group::new(child.id() as libc::pid_t))
}

/// Sends `SIGTERM` to each of `groups` and `SIGKILL` to those still alive `grace` later.
///
/// A group that was hung up is not sent `SIGTERM`, because the bash of macOS could then lose its history.
pub(crate) fn terminate(groups: &[Group], grace: Duration) {
    let running = groups.iter().filter(|group| !group.hung_up.load(Ordering::SeqCst));
    running.for_each(|group| group.signal(libc::SIGTERM));
    let until = Instant::now() + grace;
    while groups.iter().any(Group::alive) && Instant::now() < until {
        thread::sleep(Duration::from_millis(5));
    }
    kill(groups);
}

/// Sends `SIGKILL` to each of `groups` until none is alive or [`KILL_LIMIT`] passes.
///
/// One signal is not enough, because it misses a process that a member of the group is forking at that moment.
pub(crate) fn kill(groups: &[Group]) {
    let until = Instant::now() + KILL_LIMIT;
    loop {
        groups.iter().for_each(|group| group.signal(libc::SIGKILL));
        if !groups.iter().any(Group::alive) || Instant::now() >= until {
            return;
        }
        thread::sleep(Duration::from_millis(1));
    }
}

/// Returns the signal that ended a process with `status`.
pub(crate) fn signal(status: &ExitStatus) -> Option<i32> {
    status.signal()
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Read};
    use std::process::Stdio;

    use super::*;

    #[test]
    fn a_group_that_was_hung_up_is_not_sent_a_second_signal_to_end() {
        let script = "trap 'echo hangup' HUP; trap 'echo end' TERM; echo ready
            while kill -0 $PPID; do sleep 0.01; done";
        for (hung_up, printed) in [(true, "hangup\n"), (false, "end\n")] {
            let mut command = Command::new("sh");
            command.args(["-c", script]).stdout(Stdio::piped());
            prepare(&mut command);
            let mut child = command.spawn().unwrap();
            let group = adopt(&child).unwrap();
            let mut output = BufReader::new(child.stdout.take().unwrap());
            output.read_line(&mut String::new()).unwrap();
            let exited = thread::spawn(move || child.wait());
            if hung_up {
                group.hang_up();
            }
            terminate(&[group], Duration::from_millis(500));
            let mut rest = String::new();
            output.read_to_string(&mut rest).unwrap();
            assert_eq!(rest, printed);
            exited.join().unwrap().unwrap();
        }
    }
}
