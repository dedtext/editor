//! The windows of the process, and what waits for each of them.
//!
//! Each window keeps an entry here with its folders and the number of its native window. A window finds another one
//! here to show a path or to take a tab. The app finds here the window for a path that a run of `ded` sent.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::mpsc;

use crate::system::instance::{Sent, Waiter};
use crate::system::work;
use crate::window::WindowId;
use crate::workspace::FilePath;

/// A request that waits for a window.
pub(crate) enum Arrival {
    /// A folder or a file to show. The window comes to the front.
    Open(Sent),
    /// A tab from another window, and the answer that the other window waits for.
    Tab(Handoff, Reply),
}

/// A tab that moves to another window.
#[derive(Clone)]
pub(crate) struct Handoff {
    pub(crate) path: FilePath,
    /// The tab's text with any unsaved changes.
    pub(crate) text: Option<String>,
    /// The undo history that leads to the text.
    pub(crate) history: Option<crate::document::doc::MovedHistory>,
    /// The running terminal of a terminal's tab.
    pub(crate) terminal: Option<crate::features::terminal::MovingTerminal>,
    /// The anchor and the head of the selection, in chars.
    pub(crate) selection: (usize, usize),
    /// The screen point where the tab was dropped.
    pub(crate) at: (f64, f64),
}

/// The answer to the window that sent a tab. Dropping the reply tells the sender that the tab could not move.
pub(crate) struct Reply(mpsc::Sender<Result<(), String>>);

impl Reply {
    /// Makes a reply and the end that the sending window waits on.
    pub(crate) fn new() -> (Reply, mpsc::Receiver<Result<(), String>>) {
        let (sender, answer) = mpsc::channel();
        (Reply(sender), answer)
    }

    /// Accepts the tab, so that the other window closes its own copy.
    pub(crate) fn accept(self) {
        let _ = self.0.send(Ok(()));
    }

    /// Refuses the tab and tells the other window `why`.
    pub(crate) fn refuse(self, why: &str) {
        let _ = self.0.send(Err(why.to_string()));
    }
}

#[derive(Default)]
struct Entry {
    id: WindowId,
    folders: Vec<PathBuf>,
    /// The files that the window shows, or opens on its first frame.
    files: Vec<PathBuf>,
    /// The projects of the files that the window shows outside its folders.
    projects: Vec<PathBuf>,
    /// The file of the run of `ded --wait` that the window opened for.
    awaiting: Option<PathBuf>,
    /// The number of the native window on a platform that gives one.
    number: Option<isize>,
    waker: Option<work::Waker>,
    arrivals: Vec<Arrival>,
    /// The runs of `ded --wait` that wait for the tabs of their files to close.
    waiters: Vec<Waiter>,
    /// The bytes of the images that the window keeps.
    images: usize,
}

static WINDOWS: Mutex<Vec<Entry>> = Mutex::new(Vec::new());

fn with<R>(id: WindowId, change: impl FnOnce(&mut Entry) -> R) -> Option<R> {
    work::lock(&WINDOWS).iter_mut().find(|entry| entry.id == id).map(change)
}

/// Adds the window `id`. The window can take requests before its first frame.
pub(crate) fn register(id: WindowId) {
    let mut windows = work::lock(&WINDOWS);
    if !windows.iter().any(|entry| entry.id == id) {
        windows.push(Entry { id, ..Entry::default() });
    }
}

/// Removes the window `id`, ending its runs of `ded --wait` and sending its incoming tabs back.
pub(crate) fn remove(id: WindowId) {
    let gone = {
        let mut windows = work::lock(&WINDOWS);
        let at = windows.iter().position(|entry| entry.id == id);
        let gone = at.map(|at| windows.remove(at));
        if gone.as_ref().is_some_and(|entry| !entry.folders.is_empty()) {
            wake_all(&windows);
        }
        gone
    };
    // The waiters write to their runs as they drop, outside the lock.
    drop(gone);
}

/// Records the folders, the native window and the waker of the window `id`.
pub(crate) fn update(id: WindowId, folders: &[PathBuf], number: Option<isize>, waker: work::Waker) {
    let mut windows = work::lock(&WINDOWS);
    let Some(entry) = windows.iter_mut().find(|entry| entry.id == id) else { return };
    (entry.number, entry.waker) = (number, Some(waker));
    if entry.folders != folders {
        entry.folders = folders.to_vec();
        // The other windows tint themselves or stop, since the count of windows with folders may have changed.
        wake_all(&windows);
    }
}

/// Records that the window `id` keeps `bytes` of images, and returns the bytes that every window keeps past `budget`.
///
/// A window whose images grew past the budget wakes the others, so that they drop the images that they do not show.
pub(crate) fn tally_images(id: WindowId, bytes: usize, budget: usize) -> usize {
    let mut windows = work::lock(&WINDOWS);
    let Some(entry) = windows.iter_mut().find(|entry| entry.id == id) else { return 0 };
    let grew = bytes > entry.images;
    entry.images = bytes;
    let over = windows.iter().map(|entry| entry.images).sum::<usize>().saturating_sub(budget);
    if grew && over > 0 {
        let others = windows.iter().filter(|entry| entry.id != id && entry.images > 0);
        others.filter_map(|entry| entry.waker.as_ref()).for_each(work::Waker::wake);
    }
    over
}

/// Wakes each window, so that it draws once more.
fn wake_all(windows: &[Entry]) {
    windows.iter().filter_map(|entry| entry.waker.as_ref()).for_each(work::Waker::wake);
}

/// Counts the open windows that have folders.
pub(crate) fn with_folders() -> usize {
    work::lock(&WINDOWS).iter().filter(|entry| !entry.folders.is_empty()).count()
}

/// Reserves the window `id` for the run of `ded --wait` on `file`.
///
/// The window has no folders and no files here, so that no other run of `ded` goes to it.
pub(crate) fn await_file(id: WindowId, file: PathBuf) {
    with(id, |entry| entry.awaiting = Some(file));
}

/// Claims the window that waits for the run of `ded --wait` on `file`.
pub(crate) fn claim(file: &Path) -> Option<WindowId> {
    let mut windows = work::lock(&WINDOWS);
    let entry = windows.iter_mut().find(|entry| entry.awaiting.as_deref() == Some(file))?;
    entry.awaiting = None;
    Some(entry.id)
}

/// Records the files that the window `id` shows.
pub(crate) fn show_files(id: WindowId, files: Vec<PathBuf>) {
    with(id, |entry| entry.files = files);
}

/// Records the projects of the files that the window `id` shows outside its folders.
pub(crate) fn serve_projects(id: WindowId, projects: Vec<PathBuf>) {
    with(id, |entry| entry.projects = projects);
}

/// Leaves `arrival` for the window `id` and wakes the window.
///
/// Returns false where no such window is open. A hidden window wakes too.
pub(crate) fn post(id: WindowId, arrival: Arrival) -> bool {
    let shows = matches!(arrival, Arrival::Open(_));
    let Some(waker) = with(id, |entry| {
        entry.arrivals.push(arrival);
        entry.waker.clone()
    }) else {
        return false;
    };
    if let Some(waker) = waker {
        let (ctx, viewport) = (waker.ctx(), waker.viewport());
        if shows {
            crate::window::raise(ctx, viewport);
        }
        crate::window::paint_hidden(ctx, viewport);
    }
    true
}

/// Leaves the run of `ded --wait` of `waiter` with the window `id`.
pub(crate) fn wait(id: WindowId, waiter: Waiter) {
    with(id, |entry| entry.waiters.push(waiter));
}

/// Whether the window `id` is open.
#[cfg(test)]
pub(crate) fn is_open(id: WindowId) -> bool {
    work::lock(&WINDOWS).iter().any(|entry| entry.id == id)
}

/// Takes what arrived for the window `id`.
pub(crate) fn take(id: WindowId) -> Vec<Arrival> {
    with(id, |entry| std::mem::take(&mut entry.arrivals)).unwrap_or_default()
}

/// Lets go each run of `ded --wait` on the window `id` whose file's tab has closed.
pub(crate) fn release(id: WindowId, open: impl Fn(&str) -> bool) {
    let released = with(id, |entry| {
        let mut released = Vec::new();
        for mut waiter in std::mem::take(&mut entry.waiters) {
            let shown = open(&FilePath::from(&waiter.path));
            let waits = shown || !waiter.seen;
            waiter.seen |= shown;
            match waits {
                true => entry.waiters.push(waiter),
                false => released.push(waiter),
            }
        }
        released
    });
    // The waiters write to their runs as they drop, outside the lock.
    drop(released);
}

/// Finds the window other than `but` that shows the file `path`, or else whose folders contain `path` most closely.
pub(crate) fn nearest(path: &Path, but: Option<WindowId>) -> Option<WindowId> {
    let windows = work::lock(&WINDOWS);
    let is_other = |entry: &&Entry| Some(entry.id) != but;
    let depth = |entry: &Entry| {
        if entry.files.iter().any(|file| file == path) {
            return Some(usize::MAX);
        }
        // A project that a window serves counts as one of its folders, so that one server runs for it.
        let folders = entry.folders.iter().chain(&entry.projects).filter(|f| path.starts_with(f));
        folders.map(|folder| folder.components().count()).max()
    };
    let nearest = windows.iter().filter(is_other).filter_map(|e| Some((depth(e)?, e.id)));
    nearest.max_by_key(|(depth, _)| *depth).map(|(_, id)| id)
}

/// Finds the window other than `but` that has the folder `folder` open.
pub(crate) fn having(folder: &Path, but: WindowId) -> Option<WindowId> {
    let windows = work::lock(&WINDOWS);
    let on = |entry: &&Entry| entry.id != but && entry.folders.iter().any(|f| f == folder);
    windows.iter().find(on).map(|entry| entry.id)
}

/// Finds the window whose native window has the number `number`.
pub(crate) fn numbered(number: isize) -> Option<WindowId> {
    let windows = work::lock(&WINDOWS);
    windows.iter().find(|entry| entry.number == Some(number)).map(|entry| entry.id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_goes_to_the_window_of_its_deepest_folder() {
        let (outer, inner) = (WindowId::next(), WindowId::next());
        register(outer);
        register(inner);
        let waker = || work::Waker::new(&egui::Context::default());
        update(outer, &[PathBuf::from("/a")], Some(1), waker());
        update(inner, &[PathBuf::from("/a/b")], Some(2), waker());
        assert_eq!(nearest(Path::new("/a/b/c.txt"), None), Some(inner));
        assert_eq!(nearest(Path::new("/a/b/c.txt"), Some(inner)), Some(outer));
        assert_eq!(nearest(Path::new("/z"), None), None);
        assert_eq!(having(Path::new("/a"), inner), Some(outer));
        assert_eq!(numbered(2), Some(inner));
        remove(outer);
        remove(inner);
        assert!(!is_open(outer));
    }

    #[test]
    fn images_count_across_windows_and_growth_past_the_budget_wakes_the_windows_with_images() {
        let (busy, idle, empty) = (WindowId::next(), WindowId::next(), WindowId::next());
        let contexts =
            [egui::Context::default(), egui::Context::default(), egui::Context::default()];
        for (id, ctx) in [busy, idle, empty].into_iter().zip(&contexts) {
            register(id);
            update(id, &[], None, work::Waker::new(ctx));
        }
        let woken = || contexts.each_ref().map(egui::Context::has_requested_repaint);
        let settle = || {
            contexts
                .iter()
                .for_each(|ctx| (0..3).for_each(|_| _ = ctx.run_ui(Default::default(), |_| {})))
        };
        settle();
        assert_eq!(tally_images(idle, 60, 100), 0);
        assert_eq!(tally_images(busy, 30, 100), 0);
        assert_eq!(woken(), [false, false, false]);
        assert_eq!(tally_images(busy, 70, 100), 30);
        assert_eq!(woken(), [false, true, false]);
        assert_eq!(tally_images(idle, 10, 100), 0);
        [busy, idle, empty].into_iter().for_each(remove);
    }

    #[test]
    fn a_window_takes_what_was_posted_and_its_removal_answers_its_tabs_and_runs() {
        let id = WindowId::next();
        register(id);
        let sent = Sent { path: PathBuf::from("/a"), marks: String::new() };
        assert!(post(id, Arrival::Open(sent.clone())));
        assert!(matches!(&take(id)[..], [Arrival::Open(got)] if *got == sent));
        let (reply, answer) = Reply::new();
        let (path, selection, at) = ("/a".into(), (0, 0), (0.0, 0.0));
        let handoff = Handoff { path, text: None, history: None, terminal: None, selection, at };
        post(id, Arrival::Tab(handoff, reply));
        remove(id);
        assert!(answer.recv().is_err(), "a closed window answers no tab");
        assert!(!post(id, Arrival::Open(sent)));
    }

    #[test]
    fn a_file_goes_to_the_window_that_serves_its_project_and_a_folder_of_its_own_wins() {
        let (serving, other) = (WindowId::next(), WindowId::next());
        register(serving);
        register(other);
        serve_projects(serving, vec![PathBuf::from("/route-project/p")]);
        assert_eq!(nearest(Path::new("/route-project/p/src/b.rs"), None), Some(serving));
        assert_eq!(nearest(Path::new("/route-project/q/b.rs"), None), None);
        with(other, |entry| entry.folders = vec![PathBuf::from("/route-project/p/src")]);
        assert_eq!(nearest(Path::new("/route-project/p/src/b.rs"), None), Some(other));
        remove(serving);
        remove(other);
    }
}
