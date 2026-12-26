//! Watches the editor's executable so that a window offers to restart after a rebuild, and starts the new build.
//!
//! The new build writes a byte to its stdout as its windows open. The old build keeps its windows and shells until then.
//!
//! `cargo install` writes the new build next to the old one and renames it over the old, so that the path then names
//! another file. The watch compares the file's device, inode, size and modification time with those of the last build.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, SystemTime};

use crate::system::work;

/// The time between two looks at the executable.
pub const INTERVAL: Duration = Duration::from_secs(2);

/// Starts the new build with `command`, and returns once the new build has called [`report_open`].
///
/// A new build that ends or takes too long before that is no longer running when this function fails.
pub fn start_new_build(command: &mut Command) -> Result<(), String> {
    let log = crate::system::storage::cache().join("restart.log");
    let errors = std::fs::File::create(&log).map_or_else(|_| Stdio::null(), Stdio::from);
    let limit = crate::system::Limits::default().background;
    start_within(command.stderr(errors), limit)
        .map_err(|why| format!("{why}\nSee {}", crate::native(&log)))
}

fn start_within(command: &mut Command, limit: Duration) -> Result<(), String> {
    let mut child = work::spawn(command.stdout(Stdio::piped())).map_err(|e| e.to_string())?;
    let (sender, opened) = mpsc::channel();
    if let Some(mut stdout) = child.stdout.take() {
        std::thread::spawn(move || sender.send(stdout.read_exact(&mut [0]).is_ok()));
    }
    let why = match opened.recv_timeout(limit) {
        Ok(true) => return Ok(()),
        Err(mpsc::RecvTimeoutError::Timeout) => "The new build took too long to open".to_string(),
        Ok(false) | Err(mpsc::RecvTimeoutError::Disconnected) => match ended(&mut child) {
            Some(status) => format!("The new build ended early with {status}"),
            None => "The new build ended early".to_string(),
        },
    };
    _ = child.kill();
    _ = child.wait();
    Err(why)
}

/// Waits up to a second for `child` to end by itself, and gives its status.
///
/// The stdout of a process closes a moment before its status can be read.
fn ended(child: &mut std::process::Child) -> Option<std::process::ExitStatus> {
    for _ in 0..100 {
        if let Ok(Some(status)) = child.try_wait() {
            return Some(status);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    None
}

/// Writes the byte to stdout that [`start_new_build`] waits for in the build that started this one.
pub(crate) fn report_open() {
    let mut stdout = std::io::stdout();
    _ = stdout.write_all(b"\n").and_then(|()| stdout.flush());
}

/// The device, inode, size and modification time of a file.
///
/// Windows does not give an inode, so there the device and inode are both 0.
type Identity = (u64, u64, u64, SystemTime);

fn identity(path: &Path) -> Option<Identity> {
    let meta = std::fs::metadata(path).ok()?;
    #[cfg(unix)]
    let (device, inode) = {
        use std::os::unix::fs::MetadataExt as _;
        (meta.dev(), meta.ino())
    };
    #[cfg(not(unix))]
    let (device, inode) = (0, 0);
    Some((device, inode, meta.len(), meta.modified().ok()?))
}

/// A thread that looks at an executable every interval until the watch is dropped.
pub struct Executable {
    build: Arc<AtomicU64>,
    stopped: Arc<AtomicBool>,
}

impl Executable {
    /// Watches `path` every `interval`, and calls `wake` each time another file has replaced it.
    ///
    /// A replacement counts once it has looked the same for one interval, so that a copy still being written is never
    /// started. A path that cannot be read at the start is never watched.
    pub fn watch(path: PathBuf, interval: Duration, wake: impl Fn() + Send + 'static) -> Self {
        let (build, stopped) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicBool::new(false)));
        let (newest, stopping) = (Arc::clone(&build), Arc::clone(&stopped));
        std::thread::spawn(move || {
            let Some(start) = identity(&path) else { return };
            let (mut current, mut last) = (Some(start), Some(start));
            while !stopping.load(Ordering::Acquire) {
                std::thread::sleep(interval);
                let now = identity(&path);
                if now.is_some() && now != current && now == last {
                    current = now;
                    newest.fetch_add(1, Ordering::Release);
                    wake();
                }
                last = now;
            }
        });
        Self { build, stopped }
    }

    /// Counts the builds that have replaced the executable since the watch started.
    pub fn build(&self) -> u64 {
        self.build.load(Ordering::Acquire)
    }
}

impl Drop for Executable {
    /// Ends the thread at its next look.
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use crate::testing::{folder, soon};

    #[cfg(unix)]
    fn start(script: &str, limit: Duration) -> Result<(), String> {
        super::start_within(std::process::Command::new("/bin/sh").args(["-c", script]), limit)
    }

    #[test]
    #[cfg(unix)]
    fn a_new_build_has_started_once_it_reports_that_it_opened() {
        assert_eq!(start("echo", Duration::from_secs(20)), Ok(()));
    }

    #[test]
    #[cfg(unix)]
    fn a_new_build_that_ends_before_it_opens_fails_the_restart_and_says_how_it_ended() {
        for (script, how) in [
            ("exit 3", " with exit status: 3"),
            ("kill -9 $$", " with signal: 9 (SIGKILL)"),
            ("exec sleep 30 >&-", ""),
        ] {
            let why = start(script, Duration::from_secs(20)).unwrap_err();
            assert_eq!(why, format!("The new build ended early{how}"));
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_new_build_that_does_not_open_in_time_is_ended() {
        let root = folder("restart-slow", &[]);
        let pid = root.join("pid");
        let script = format!("echo $$ > '{}'; exec sleep 30", crate::native(&pid));
        let why = start(&script, Duration::from_secs(1)).unwrap_err();
        assert_eq!(why, "The new build took too long to open");
        let id = std::fs::read_to_string(pid).unwrap().trim().parse().unwrap();
        // SAFETY: `kill` with signal 0 only checks that the process exists and has no memory to misuse.
        assert_eq!(unsafe { libc::kill(id, 0) }, -1, "the new build still runs");
    }

    #[test]
    fn a_replaced_executable_is_reported_once_after_it_settles() {
        let root = folder("executable", &[("ded", "old")]);
        let exe = root.join("ded");
        let watch = crate::system::Executable::watch(exe.clone(), Duration::from_millis(20), || {});
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(watch.build(), 0, "reported before the file changed");
        std::fs::write(root.join("edit.new"), "new build").unwrap();
        std::fs::rename(root.join("edit.new"), &exe).unwrap();
        soon(|| watch.build() == 1);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(watch.build(), 1, "reported a second time");
    }

    #[test]
    fn a_second_replacement_is_reported_after_the_first() {
        let root = folder("executable-twice", &[("ded", "old")]);
        let exe = root.join("ded");
        let watch = crate::system::Executable::watch(exe.clone(), Duration::from_millis(20), || {});
        std::thread::sleep(Duration::from_millis(100));
        for (number, build) in [(1, "first build"), (2, "second build")] {
            std::fs::write(root.join("ded.new"), build).unwrap();
            std::fs::rename(root.join("ded.new"), &exe).unwrap();
            soon(|| watch.build() == number);
        }
    }
}
