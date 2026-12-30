//! The watch of single files outside the workspace's folders.
//!
//! On macOS each file and its folder are watched with kqueue, so the thread sleeps until one of them changes.
//! The folder reports a file that is replaced, deleted or written again. Elsewhere the files are polled.
//!
//! Only the first files have a descriptor each, because macOS gives an app 256 by default.
//! The watch does not see a later file that is written in place.

use crate::system::work;
use crate::workspace::FilePath;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// The files that are watched one by one, and the thread that watches them.
#[derive(Default)]
pub struct FileWatcher {
    paths: Vec<FilePath>,
    running: Option<Arc<Watch>>,
}

/// The state that a watcher shares with its thread.
struct Watch {
    /// The files to watch until the watcher drops.
    wanted: Mutex<Option<Vec<PathBuf>>>,
    /// Whether a file changed since [`FileWatcher::take_changed`] last said so.
    changed: AtomicBool,
    #[cfg(target_os = "macos")]
    queue: std::os::fd::OwnedFd,
    #[cfg(not(target_os = "macos"))]
    wake: std::sync::Condvar,
}

impl FileWatcher {
    /// The files that are watched, in the order that [`FileWatcher::watch`] gave them.
    #[cfg(test)]
    pub fn paths(&self) -> &[FilePath] {
        &self.paths
    }

    /// Watches only the files of `paths`, asking `ctx` for a frame when one changes.
    ///
    /// A file newly watched counts as changed, because it may have changed before its watch began.
    pub fn watch(&mut self, paths: Vec<FilePath>, ctx: &egui::Context) {
        if paths == self.paths {
            return;
        }
        let wanted = Some(paths.iter().map(PathBuf::from).collect());
        self.paths = paths;
        match &self.running {
            Some(watch) => {
                *work::lock(&watch.wanted) = wanted;
                watch.wake();
            }
            None if self.paths.is_empty() => {}
            None => self.running = Watch::start(wanted, work::Waker::new(ctx)),
        }
    }

    /// Returns whether a file changed since the last call.
    pub fn take_changed(&self) -> bool {
        self.running.as_ref().is_some_and(|watch| watch.changed.swap(false, Ordering::Relaxed))
    }
}

impl Drop for FileWatcher {
    fn drop(&mut self) {
        if let Some(watch) = &self.running {
            *work::lock(&watch.wanted) = None;
            watch.wake();
        }
    }
}

impl Watch {
    fn tell(&self, waker: &work::Waker) {
        self.changed.store(true, Ordering::Relaxed);
        waker.wake();
    }
}

#[cfg(target_os = "macos")]
mod kqueue {
    use std::collections::{HashMap, HashSet};
    use std::fs::File;
    use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
    use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};

    use super::Watch;
    use crate::system::work;

    /// The changes to a file that make it read again.
    const FILE_NOTES: u32 = libc::NOTE_WRITE
        | libc::NOTE_EXTEND
        | libc::NOTE_ATTRIB
        | libc::NOTE_DELETE
        | libc::NOTE_RENAME
        | libc::NOTE_REVOKE;
    /// The changes to a folder that may have replaced the file.
    const FOLDER_NOTES: u32 =
        libc::NOTE_WRITE | libc::NOTE_DELETE | libc::NOTE_RENAME | libc::NOTE_REVOKE;

    /// The most files with a descriptor of their own.
    const MAX_OPEN: usize = 64;

    struct Watched {
        path: PathBuf,
        file: Option<File>,
        /// The device and inode of the file at the path.
        node: Option<(u64, u64)>,
    }

    fn event(ident: usize, filter: i16, flags: u16, fflags: u32) -> libc::kevent {
        let udata = std::ptr::null_mut();
        libc::kevent { ident, filter, flags, fflags, data: 0, udata }
    }

    fn node(path: &Path) -> Option<(u64, u64)> {
        let meta = std::fs::metadata(path).ok()?;
        Some((meta.dev(), meta.ino()))
    }

    impl Watch {
        pub(super) fn start(wanted: Option<Vec<PathBuf>>, ctx: work::Waker) -> Option<Arc<Watch>> {
            // SAFETY: kqueue takes no arguments and returns a new descriptor or -1.
            let fd = unsafe { libc::kqueue() };
            if fd < 0 {
                return None;
            }
            // SAFETY: the descriptor is new and owned by nothing else.
            let queue = unsafe { OwnedFd::from_raw_fd(fd) };
            let watch =
                Arc::new(Watch { wanted: Mutex::new(wanted), changed: Default::default(), queue });
            // The thread wakes for its own events as for a file's.
            watch.change(&[event(0, libc::EVFILT_USER, libc::EV_ADD | libc::EV_CLEAR, 0)]);
            let thread = Arc::clone(&watch);
            let spawned = std::thread::Builder::new()
                .name("file watcher".into())
                .spawn(move || thread.run(&ctx));
            spawned.ok().map(|_| watch)
        }

        pub(super) fn wake(&self) {
            self.change(&[event(0, libc::EVFILT_USER, 0, libc::NOTE_TRIGGER)]);
        }

        /// Registers `changes` with the queue, ignoring a descriptor that was closed since.
        fn change(&self, changes: &[libc::kevent]) {
            let queue = self.queue.as_raw_fd();
            let count = changes.len() as i32;
            // SAFETY: `changes` is valid for `count` events, and no events are received.
            unsafe {
                libc::kevent(
                    queue,
                    changes.as_ptr(),
                    count,
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null(),
                )
            };
        }

        /// Opens `path` only to watch it for the changes of `notes`.
        fn open(&self, path: &Path, notes: u32) -> Option<File> {
            let file = File::options().read(true).custom_flags(libc::O_EVTONLY).open(path).ok()?;
            let flags = libc::EV_ADD | libc::EV_CLEAR;
            self.change(&[event(file.as_raw_fd() as usize, libc::EVFILT_VNODE, flags, notes)]);
            Some(file)
        }

        fn run(&self, ctx: &work::Waker) {
            let mut files: Vec<Watched> = Vec::new();
            let mut folders: HashMap<PathBuf, File> = HashMap::new();
            let mut events = [event(0, 0, 0, 0); 16];
            loop {
                let Some(wanted) = work::lock(&self.wanted).clone() else { return };
                // Closing a descriptor takes its events out of the queue.
                let paths: HashSet<&PathBuf> = wanted.iter().collect();
                files.retain(|w| paths.contains(&w.path));
                let parents: HashSet<&Path> = wanted.iter().filter_map(|p| p.parent()).collect();
                folders.retain(|folder, _| parents.contains(folder.as_path()));
                for folder in parents {
                    if !folders.contains_key(folder)
                        && let Some(file) = self.open(folder, FOLDER_NOTES)
                    {
                        folders.insert(folder.to_path_buf(), file);
                    }
                }
                let old: HashSet<PathBuf> = files.iter().map(|w| w.path.clone()).collect();
                let mut open = files.iter().filter(|w| w.file.is_some()).count();
                for path in wanted.iter().filter(|path| !old.contains(*path)) {
                    let file = (open < MAX_OPEN).then(|| self.open(path, FILE_NOTES)).flatten();
                    open += usize::from(file.is_some());
                    files.push(Watched { node: node(path), path: path.clone(), file });
                }
                if files.len() > old.len() {
                    self.tell(ctx);
                }
                let (queue, size) = (self.queue.as_raw_fd(), events.len() as i32);
                let out = events.as_mut_ptr();
                // SAFETY: `events` is valid for `size` events, and the null timeout waits until one comes.
                let count = unsafe {
                    libc::kevent(queue, std::ptr::null(), 0, out, size, std::ptr::null())
                };
                let mut changed = false;
                let seen = events[..count.max(0) as usize].iter();
                for seen in seen.filter(|seen| seen.filter == libc::EVFILT_VNODE) {
                    let is = |file: &File| file.as_raw_fd() == seen.ident as i32;
                    let gone = seen.fflags
                        & (libc::NOTE_DELETE | libc::NOTE_RENAME | libc::NOTE_REVOKE)
                        != 0;
                    let folder = folders.iter().find(|(_, file)| is(file)).map(|(f, _)| f.clone());
                    if let Some(folder) = folder.as_ref().filter(|_| gone) {
                        folders.remove(folder);
                        if let Some(file) = self.open(folder, FOLDER_NOTES) {
                            folders.insert(folder.clone(), file);
                        }
                    }
                    for w in &mut files {
                        let is_on_file = w.file.as_ref().is_some_and(is);
                        if !is_on_file && (folder.is_none() || w.path.parent() != folder.as_deref())
                        {
                            continue;
                        }
                        // A file replaced, deleted or written again is a new node, which is watched in its place.
                        let now = node(&w.path);
                        if now != w.node || (is_on_file && gone) {
                            open -= usize::from(w.file.take().is_some());
                            if open < MAX_OPEN {
                                w.file = self.open(&w.path, FILE_NOTES);
                                open += usize::from(w.file.is_some());
                            }
                            w.node = now;
                            changed = true;
                        }
                        changed |= is_on_file;
                    }
                }
                if changed {
                    self.tell(ctx);
                }
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod poll {
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use super::Watch;
    use crate::system::work;

    /// The seconds between the reads of the files' stamps.
    const POLL: Duration = Duration::from_secs(2);

    impl Watch {
        pub(super) fn start(wanted: Option<Vec<PathBuf>>, ctx: work::Waker) -> Option<Arc<Watch>> {
            let watch = Arc::new(Watch {
                wanted: Mutex::new(wanted),
                changed: Default::default(),
                wake: Default::default(),
            });
            let thread = Arc::clone(&watch);
            let spawned = std::thread::Builder::new()
                .name("file watcher".into())
                .spawn(move || thread.run(&ctx));
            spawned.ok().map(|_| watch)
        }

        pub(super) fn wake(&self) {
            self.wake.notify_one();
        }

        fn run(&self, ctx: &work::Waker) {
            let mut stamps: Vec<(PathBuf, crate::document::doc::Stamp)> = Vec::new();
            loop {
                // The lock is let go of before the wake. A wake waits for egui's lock, and egui drops a closed window's
                // watcher with that lock held, which then waits for this one.
                let Some(paths) = work::lock(&self.wanted).clone() else { return };
                let before = std::mem::take(&mut stamps);
                let stamp = |path: &PathBuf| (path.clone(), crate::document::doc::stamp(path));
                stamps = paths.iter().map(stamp).collect();
                if stamps.iter().any(|entry| !before.contains(entry)) {
                    self.tell(ctx);
                }
                // Files wanted since the clone are read at once, because their notification has passed.
                let wanted = work::lock(&self.wanted);
                let unchanged = |wanted: &mut Option<Vec<PathBuf>>| wanted.as_ref() == Some(&paths);
                drop(self.wake.wait_timeout_while(wanted, POLL, unchanged));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_watcher_drops_while_its_thread_waits_to_wake_the_window() {
        use std::sync::mpsc;
        let path = crate::testing::folder("watch-drop", &[("a.json", "")]).join("a.json");
        let ctx = egui::Context::default();
        let ((waking, woken), (release, released)) = (mpsc::channel(), mpsc::channel::<()>());
        let released = Mutex::new(released);
        // The wake waits as it does while a frame has egui's lock.
        ctx.set_request_repaint_callback(move |_| {
            _ = waking.send(());
            _ = work::lock(&released).recv();
        });
        let mut watcher = FileWatcher::default();
        watcher.watch(vec![FilePath::from(path)], &ctx);
        woken.recv_timeout(Duration::from_secs(20)).expect("the first look wakes the window");
        let (dropped, done) = mpsc::channel();
        std::thread::spawn(move || {
            drop(watcher);
            _ = dropped.send(());
        });
        let in_time = done.recv_timeout(Duration::from_secs(5));
        drop(release);
        in_time.expect("the drop waits for the wake");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn many_files_share_the_descriptor_of_their_folder_and_each_is_still_seen_when_replaced() {
        let folder = crate::testing::folder("watch-many", &[]);
        let paths: Vec<PathBuf> = (0..300).map(|n| folder.join(format!("{n}.json"))).collect();
        paths.iter().for_each(|path| std::fs::write(path, "{}").unwrap());
        let open = || std::fs::read_dir("/dev/fd").unwrap().count();
        let before = open();
        let mut watcher = FileWatcher::default();
        let names = paths.iter().map(FilePath::from);
        watcher.watch(names.collect(), &egui::Context::default());
        let changed = |what: &str| {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while !watcher.take_changed() {
                assert!(std::time::Instant::now() < deadline, "{what}");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        changed("a new watch counts as a change");
        assert!(open() - before < 80, "{} descriptors", open() - before);
        std::fs::write(&paths[0], "{ }").unwrap();
        changed("the first file was written in place");
        std::fs::write(folder.join("new"), "{ }").unwrap();
        std::fs::rename(folder.join("new"), &paths[299]).unwrap();
        changed("the last file was replaced");
    }
}
