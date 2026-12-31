//! The files of the open folder.

use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::SystemTime;

use ignore::gitignore::{Gitignore, GitignoreBuilder};

use crate::system::work;
use crate::workspace::folders::Section;
use crate::workspace::paths::{ancestors, inside, name, relocated, within};
use crate::workspace::{FilePath, push_path};

/// A folder of the tree.
///
/// A chain of folders that each contain one folder and no file is the last of them, named by its path from the first.
#[derive(Default)]
pub struct Folder {
    /// Its name and paths, shared with its rows.
    pub head: Arc<Heading>,
    pub folders: Vec<Folder>,
    /// The paths of its files.
    pub files: Vec<Arc<str>>,
}

/// The parts of a folder that its row shows.
#[derive(Default)]
pub struct Heading {
    pub name: String,
    /// Its path from the root.
    pub path: String,
    /// The paths of the folders that lead its chain, outermost first.
    pub chain: Vec<String>,
}

/// The findings of a walk of the folder.
#[derive(Default, PartialEq)]
pub struct Listing {
    /// The sorted paths of the walk.
    ///
    /// A path has `/` between its parts, and a folder's path ends in a `/`. The tree and its rows share the paths.
    pub paths: Vec<Arc<str>>,
    /// The paths of `paths` that git ignores.
    pub ignored: BTreeSet<String>,
    /// The folders of `paths` that the walk enters and in which git ignores everything.
    ///
    /// Such a folder is not empty, as one whose `.gitignore` reads `*` is. The tree mutes such a folder as ignored.
    pub ignored_within: BTreeSet<String>,
    /// The folders of `paths` that the walk found and did not enter.
    pub pending: BTreeSet<String>,
    /// Whether the walk ran out of room.
    pub full: bool,
    /// Why each folder could not be read. A key has no `/` at its end.
    pub unread: BTreeMap<String, Unread>,
    /// The files of `paths`.
    pub files: Arc<Vec<(Arc<str>, bool)>>,
    /// The `info/exclude` of each repository that the walk entered or that is around it.
    pub excludes: Excludes,
}

/// The absolute path of each `info/exclude`, and the time of the last write to a file that exists.
pub type Excludes = BTreeMap<FilePath, Option<SystemTime>>;

/// Whether each file of `excludes` was last written when `excludes` says.
pub(crate) fn excludes_unchanged(excludes: &Excludes) -> bool {
    excludes.iter().all(|(file, at)| written_at(Path::new(file.as_str())) == *at)
}

/// Reads when the file at `path` was last written.
fn written_at(path: &Path) -> Option<SystemTime> {
    path.metadata().and_then(|m| m.modified()).ok()
}

impl Listing {
    /// Adds the listing of the added folder `base`.
    pub fn add(&mut self, other: Listing, base: &str) {
        let absolute = |path: &str| Arc::<str>::from(within(base, path));
        self.paths.extend(other.paths.iter().map(|p| absolute(p)));
        self.paths.sort_unstable();
        self.ignored.extend(other.ignored.iter().map(|p| within(base, p)));
        self.ignored_within.extend(other.ignored_within.iter().map(|p| within(base, p)));
        self.full |= other.full;
        self.pending.extend(other.pending.iter().map(|p| within(base, p)));
        self.unread.extend(other.unread.into_iter().map(|(p, why)| (within(base, &p), why)));
        let files = other.files.iter().map(|(p, ignored)| (absolute(p), *ignored));
        Arc::make_mut(&mut self.files).extend(files);
        self.excludes.extend(other.excludes);
    }

    /// Moves the paths under the folder `from` to `to`.
    pub fn relocate(&mut self, from: &str, to: &str) {
        let moved = |path: String| relocated(&path, from, to).unwrap_or(path);
        let shared = |path: &mut Arc<str>| {
            if let Some(moved) = relocated(path, from, to) {
                *path = moved.into();
            }
        };
        self.paths.iter_mut().for_each(shared);
        self.paths.sort_unstable();
        Arc::make_mut(&mut self.files).iter_mut().for_each(|(path, _)| shared(path));
        for paths in [&mut self.ignored, &mut self.ignored_within, &mut self.pending] {
            *paths = std::mem::take(paths).into_iter().map(moved).collect();
        }
        let unread = std::mem::take(&mut self.unread).into_iter();
        self.unread = unread.map(|(path, why)| (moved(path), why)).collect();
        let excludes = std::mem::take(&mut self.excludes).into_iter();
        self.excludes =
            excludes.map(|(file, at)| (file.relocated(from, to).unwrap_or(file), at)).collect();
    }

    /// Whether git ignores `path` or a folder around it.
    pub fn ignores(&self, path: &str) -> bool {
        let mut folders = path.match_indices('/').map(|(at, _)| &path[..=at]);
        self.ignored.contains(path) || folders.any(|folder| self.ignored.contains(folder))
    }

    /// Whether the walk entered `folder`. The path has no `/` at its end.
    pub fn entered(&self, folder: &str) -> bool {
        let path = format!("{folder}/");
        let found = self.paths.binary_search_by(|p| (**p).cmp(&path)).is_ok();
        found && !self.ignored.contains(&path) && !self.pending.contains(&path)
    }
}

/// Whether a walk is to stop.
pub type Stop<'a> = &'a (dyn Fn() -> bool + Sync);

/// The ignore files of a folder and of the folders around it.
struct Rules {
    inherited: Option<Arc<Rules>>,
    /// Whether the folder is the top of a repository. Git's rules from outside do not apply in the repository.
    repository: bool,
    /// The matchers of `.ignore`, `.gitignore` and git's `info/exclude`. An earlier one decides.
    ///
    /// The outermost rules have git's global file in place of `info/exclude`.
    matchers: [Gitignore; 3],
}

impl Rules {
    /// Reads the ignore files that `folder` contains, and adds its `info/exclude` to `excludes`.
    fn read(
        folder: &Path,
        inherited: Option<Arc<Rules>>,
        excludes: &mut Excludes,
        contains: impl Fn(&str) -> bool,
    ) -> Option<Arc<Rules>> {
        let file = |name: &str| contains(name).then(|| folder.join(name));
        let repository = contains(".git");
        let exclude = repository.then(|| exclude_file(folder)).flatten();
        if let Some(file) = &exclude {
            excludes.insert(FilePath::from(file), written_at(file));
        }
        let files = [file(".ignore"), file(".gitignore"), exclude];
        if !repository && files.iter().all(Option::is_none) {
            return inherited;
        }
        let matchers = files.map(|file| {
            let mut builder = GitignoreBuilder::new(folder);
            // A line that is not a pattern is left out, as git leaves it out.
            _ = file.map(|file| builder.add(file));
            builder.build().unwrap_or_else(|_| Gitignore::empty())
        });
        Some(Arc::new(Rules { inherited, repository, matchers }))
    }

    /// Reads the ignore files that apply to `root` from outside it, and only git's global one unless `outer`.
    fn read_inherited(root: &Path, outer: bool, excludes: &mut Excludes) -> Option<Arc<Rules>> {
        let (global, _) = GitignoreBuilder::new(root).build_global();
        let matchers = [Gitignore::empty(), Gitignore::empty(), global];
        let global = Some(Arc::new(Rules { inherited: None, repository: false, matchers }));
        let folders: Vec<&Path> = root.ancestors().skip(1).filter(|_| outer).collect();
        folders.into_iter().rev().fold(global, |inherited, folder| {
            Rules::read(folder, inherited, excludes, |name| folder.join(name).exists())
        })
    }

    /// Whether the file or folder at `path` is ignored.
    fn ignores(&self, path: &Path, is_dir: bool) -> bool {
        let chain = |git: bool| {
            let mut outside = false;
            std::iter::successors(Some(self), |rules| rules.inherited.as_deref()).filter(
                move |rules| {
                    let applies = !(git && outside) || rules.inherited.is_none();
                    outside |= rules.repository;
                    applies
                },
            )
        };
        let found = (0..self.matchers.len())
            .flat_map(|kind| chain(kind > 0).map(move |rules| &rules.matchers[kind]))
            .filter(|matcher| !matcher.is_empty())
            .map(|matcher| matcher.matched(path, is_dir))
            .find(|found| !found.is_none());
        found.is_some_and(|found| found.is_ignore())
    }
}

/// Locates git's `info/exclude` for the repository or worktree at `folder`.
fn exclude_file(folder: &Path) -> Option<PathBuf> {
    let git = folder.join(".git");
    if git.is_dir() {
        return Some(git.join("info/exclude"));
    }
    let text = std::fs::read_to_string(git).ok()?;
    let git = folder.join(text.strip_prefix("gitdir:")?.trim());
    let common = std::fs::read_to_string(git.join("commondir")).unwrap_or_default();
    // The watchers name a folder by its canonical path.
    let common = dunce::canonicalize(git.join(common.trim())).ok()?;
    Some(common.join("info/exclude"))
}

/// A folder that a walk is to enter.
struct Entrance {
    /// The path from the root. Every path but the root's empty one ends in a `/`.
    path: String,
    on_disk: PathBuf,
    inherited: Option<Arc<Rules>>,
}

/// The findings of one thread of a walk.
#[derive(Default)]
struct Found {
    paths: Vec<Arc<str>>,
    ignored: Vec<String>,
    /// The folders without room for their entries.
    pending: Vec<String>,
    unread: Vec<(String, Unread)>,
    excludes: Excludes,
}

/// The folders that a walk has yet to enter.
#[derive(Default)]
struct Queue {
    next: VecDeque<Entrance>,
    /// The hidden folders. They wait for every visible one.
    hidden: Vec<Entrance>,
    /// Whether the walk has come to the hidden folders.
    in_hidden: bool,
    /// The count of threads in a folder.
    busy: usize,
}

/// The parallel walk of [`list`].
struct Walk<'a> {
    repository: bool,
    max: usize,
    stop: Stop<'a>,
    /// The count of the paths found.
    count: AtomicUsize,
    queue: Mutex<Queue>,
    /// Notified when the queue gains folders or the walk ends.
    changed: Condvar,
}

impl Walk<'_> {
    /// Enters folders until none is left or the walk has no room.
    fn run(&self) -> Found {
        let mut found = Found::default();
        while let Some(folder) = self.next() {
            let room = self.max.saturating_sub(self.count.load(Ordering::Relaxed));
            let inner = self.enter(folder, room, &mut found);
            self.leave(inner);
        }
        found
    }

    /// Waits for the next folder to enter.
    fn next(&self) -> Option<Entrance> {
        let mut queue = work::lock(&self.queue);
        loop {
            if (self.stop)() || self.count.load(Ordering::Relaxed) >= self.max {
                return None;
            }
            if let Some(folder) = queue.next.pop_front() {
                queue.busy += 1;
                return Some(folder);
            }
            if queue.busy == 0 {
                if queue.hidden.is_empty() {
                    return None;
                }
                queue.in_hidden = true;
                queue.next = std::mem::take(&mut queue.hidden).into();
                self.changed.notify_all();
                continue;
            }
            queue = self.changed.wait(queue).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Queues the folders `inner` of a folder that a thread has read.
    fn leave(&self, inner: Vec<Entrance>) {
        let mut queue = work::lock(&self.queue);
        queue.busy = queue.busy.saturating_sub(1);
        for folder in inner {
            let name = folder.on_disk.file_name().unwrap_or_default();
            match !queue.in_hidden && name.as_encoded_bytes().starts_with(b".") {
                true => queue.hidden.push(folder),
                false => queue.next.push_back(folder),
            }
        }
        // The other threads also wake to end once nothing is left.
        self.changed.notify_all();
    }

    /// Reads `folder` and returns the folders in it to enter.
    ///
    /// A folder with more than `room` entries is left pending.
    fn enter(&self, folder: Entrance, room: usize, found: &mut Found) -> Vec<Entrance> {
        let Entrance { path: base, on_disk, inherited } = folder;
        let read = on_disk.read_dir().map(|entries| {
            let entries =
                entries.flatten().filter_map(|e| Some((e.file_name(), e.file_type().ok()?)));
            entries.take(room.saturating_add(1)).collect::<Vec<_>>()
        });
        let entries = match read {
            Ok(entries) if entries.len() > room => {
                found.pending.push(base);
                return Vec::new();
            }
            Ok(entries) => entries,
            // A folder removed since the walk found it has nothing to report.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
            Err(error) => {
                found.unread.push((base.trim_end_matches('/').to_string(), Unread::from(&error)));
                return Vec::new();
            }
        };
        let contains = |name: &str| entries.iter().any(|(entry, _)| entry == name);
        let rules = Rules::read(&on_disk, inherited, &mut found.excludes, contains);
        let (mut inner, mut path, count) = (Vec::new(), base.clone(), found.paths.len());
        for (name, kind) in entries {
            if !kind.is_dir() && !kind.is_file() {
                continue;
            }
            let at = on_disk.join(&name);
            let mac = name == ".DS_Store";
            let ignored = (name == ".git")
                || rules.as_ref().is_some_and(|rules| rules.ignores(&at, kind.is_dir()));
            if mac && (ignored || !self.repository) {
                continue;
            }
            path.truncate(base.len());
            push_path(&mut path, Path::new(&name));
            if kind.is_dir() {
                path.push('/');
            }
            found.paths.push(path.as_str().into());
            if ignored {
                found.ignored.push(path.clone());
            } else if kind.is_dir() {
                inner.push(Entrance { path: path.clone(), on_disk: at, inherited: rules.clone() });
            }
        }
        self.count.fetch_add(found.paths.len() - count, Ordering::Relaxed);
        inner
    }
}

/// Lists the files and folders under `root` that the tree shows.
///
/// Hidden files are listed, and `.git` is ignored. A `.DS_Store` is listed only in a git repository.
///
/// The walk enters no more folders after `max` paths. Hidden folders come last, so that a cache does not take
/// the room of the visible files. With `max` at zero the walk enters only `root`.
///
/// It fails as soon as `stop` is true.
pub fn list(root: &Path, max: usize, stop: Stop) -> Result<Listing, String> {
    walk(root, (in_repository(root), true), max, stop)
}

/// Lists the files and folders under a `folder` that an earlier walk left out.
///
/// The ignore files around a folder that they ignore would leave out everything in it, so they do not apply to a folder
/// that is `ignored`. A `.DS_Store` is left out.
pub fn list_left_out(
    folder: &Path,
    ignored: bool,
    max: usize,
    stop: Stop,
) -> Result<Listing, String> {
    walk(folder, (false, !ignored), max, stop)
}

/// The reason that a folder could not be read.
#[derive(Clone, Debug, PartialEq)]
pub enum Unread {
    /// The person may not read it.
    Denied,
    Failed(String),
}

impl From<&std::io::Error> for Unread {
    fn from(error: &std::io::Error) -> Unread {
        match error.kind() {
            std::io::ErrorKind::PermissionDenied => Unread::Denied,
            _ => Unread::Failed(error.to_string()),
        }
    }
}

impl std::fmt::Display for Unread {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            Unread::Denied => "Permission denied",
            Unread::Failed(why) => why,
        })
    }
}

/// The folder of the home folder where programs keep their data.
const PROGRAM_DATA: Option<&str> = match () {
    _ if cfg!(target_os = "macos") => Some("Library"),
    _ if cfg!(windows) => Some("AppData"),
    _ => None,
};

/// Whether a walk of `root` leaves the folder `name` in it until a person opens the folder.
///
/// The root of a disk contains other disks, devices and the system. In the home folder the caches of programs outnumber
/// a person's own files, and macOS asks for permission to read some of them.
pub(crate) fn waits(root: &Path, home: Option<&Path>, name: &std::ffi::OsStr) -> bool {
    let programs = || {
        name.as_encoded_bytes().starts_with(b".") || PROGRAM_DATA.is_some_and(|data| name == data)
    };
    root.parent().is_none() || (home == Some(root) && programs())
}

/// Walks `root` for [`list`] on several threads.
///
/// The ignore files of the folders around `root` apply where `outer` is true.
pub(crate) fn walk(
    root: &Path,
    (repository, outer): (bool, bool),
    max: usize,
    stop: Stop,
) -> Result<Listing, String> {
    let root = dunce::canonicalize(root).map_err(|e| Unread::from(&e).to_string())?;
    root.read_dir().map_err(|e| Unread::from(&e).to_string())?;
    let walk = Walk {
        repository,
        max,
        stop,
        count: AtomicUsize::new(0),
        queue: Mutex::default(),
        changed: Condvar::new(),
    };
    let mut first = Found::default();
    let inherited = Rules::read_inherited(&root, outer, &mut first.excludes);
    let top = Entrance { path: String::new(), on_disk: root.clone(), inherited };
    let home = std::env::home_dir().and_then(|home| dunce::canonicalize(home).ok());
    let waits = |folder: &Entrance| {
        folder.on_disk.file_name().is_some_and(|name| waits(&root, home.as_deref(), name))
    };
    let (waiting, inner): (Vec<_>, Vec<_>) =
        walk.enter(top, usize::MAX, &mut first).into_iter().partition(waits);
    walk.leave(inner);
    // More threads than this wait on the disk rather than speed the walk up.
    let threads = std::thread::available_parallelism().map_or(4, usize::from).min(10);
    let found: Vec<Found> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..threads).map(|_| scope.spawn(|| walk.run())).collect();
        let found = threads.into_iter().map(|thread| thread.join().unwrap_or_default());
        std::iter::once(first).chain(found).collect()
    });
    if stop() {
        return Err("The walk was stopped".into());
    }
    let queue = walk.queue.into_inner().unwrap_or_else(PoisonError::into_inner);
    let left = queue.next.into_iter().chain(queue.hidden).map(|folder| folder.path);
    let mut listing = Listing { pending: left.collect(), ..Listing::default() };
    for part in found {
        listing.paths.extend(part.paths);
        listing.ignored.extend(part.ignored);
        listing.pending.extend(part.pending);
        listing.unread.extend(part.unread);
        listing.excludes.extend(part.excludes);
    }
    listing.full = !listing.pending.is_empty();
    listing.pending.extend(waiting.into_iter().map(|folder| folder.path));
    sort_on_threads(&mut listing.paths, threads, Ord::cmp);
    let files = listing.paths.iter().filter(|p| !p.ends_with('/'));
    let mut files: Vec<_> =
        files.map(|p| (Arc::clone(p), listing.ignored.contains(&**p))).collect();
    sort_on_threads(&mut files, threads, |a, b| tree_order(&a.0, &b.0));
    listing.files = Arc::new(files);
    listing.ignored_within = ignored_within(&listing.paths, &listing.ignored, &listing.pending);
    Ok(listing)
}

/// Sorts a part of `items` on each of `threads` threads, and then merges the parts.
fn sort_on_threads<T: Send>(
    items: &mut [T],
    threads: usize,
    order: impl Fn(&T, &T) -> std::cmp::Ordering + Sync,
) {
    let size = items.len().div_ceil(threads).max(1024);
    std::thread::scope(|scope| {
        for part in items.chunks_mut(size) {
            scope.spawn(|| part.sort_unstable_by(&order));
        }
    });
    // The stable sort finds the sorted parts and merges them.
    items.sort_by(&order);
}

/// Collects the folders of `paths` that contain ignored paths and no tracked file.
///
/// A folder of `ignored` is never among them. Each path marks its folders from the innermost out, and stops at one
/// already marked.
fn ignored_within(
    paths: &[Arc<str>],
    ignored: &BTreeSet<String>,
    pending: &BTreeSet<String>,
) -> BTreeSet<String> {
    let (mut with_ignored, mut tracked) = (HashSet::new(), HashSet::new());
    for path in paths {
        let marked = match ignored.contains(&**path) {
            true => &mut with_ignored,
            // A folder that was not entered may contain a tracked file.
            false if path.ends_with('/') && !pending.contains(&**path) => continue,
            false => &mut tracked,
        };
        let inner = path.strip_suffix('/').unwrap_or(path);
        for (at, _) in inner.rmatch_indices('/') {
            if !marked.insert(&path[..=at]) {
                break;
            }
        }
    }
    with_ignored.difference(&tracked).map(|folder| folder.to_string()).collect()
}

/// Whether `root` is in a git repository.
pub(crate) fn in_repository(root: &Path) -> bool {
    let root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    root.ancestors().any(|folder| folder.join(".git").exists())
}

/// The files and folders in a folder, without the folders' contents.
#[derive(Default)]
pub struct Children {
    /// The sorted paths of the first of them in the order of the tree.
    pub paths: Vec<Arc<str>>,
    /// The count of them that are left out of `paths`.
    pub more: usize,
    /// Whether `paths` has every one of them.
    pub whole: bool,
    /// Why the folder could not be read.
    pub unread: Option<Unread>,
}

impl Children {
    /// Keeps why a folder could not be read. A folder that is gone needs no reason.
    pub fn failed(error: &std::io::Error) -> Children {
        let gone = error.kind() == std::io::ErrorKind::NotFound;
        Children { unread: (!gone).then(|| Unread::from(error)), ..Children::default() }
    }
}

/// Reads the start of the file at `path`.
///
/// A shebang is found on its first line, and the language of a file whose extension is shared is found from its lines.
pub fn start(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    let size = crate::filetype::sniff::START as u64;
    std::fs::File::open(path).ok()?.take(size).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// Decodes the bytes `bytes` at the start of a file as text.
///
/// A char that the last byte cuts is left out, like [`Kind::detect`](crate::filetype::Kind::detect) does for an open file's text.
pub fn start_text(mut bytes: Vec<u8>) -> String {
    if let Err(error) = std::str::from_utf8(&bytes)
        && error.error_len().is_none()
    {
        bytes.truncate(error.valid_up_to());
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The files and folders in `folder`, up to `cap` of them.
///
/// The whole folder is read, so that those kept are the first that the tree would show. A link is left out, as the
/// walk leaves it out. A `.DS_Store` is left out too. The tree shows one only where git in a repository would track
/// it, and the walk gives that one instead.
pub fn children(root: &Path, folder: &str, cap: usize) -> std::io::Result<Children> {
    let entries = root.join(folder).read_dir()?;
    // The greatest of the heap is the last kept in the tree's order, which a name earlier in that order replaces.
    let mut first = BinaryHeap::new();
    let mut more = 0;
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else { continue };
        if !kind.is_dir() && !kind.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == ".DS_Store" {
            continue;
        }
        let order = (kind.is_file(), name.to_lowercase(), name);
        if first.len() < cap {
            first.push(order);
            continue;
        }
        more += 1;
        if first.peek().is_some_and(|last| order < *last) {
            first.pop();
            first.push(order);
        }
    }
    let path = |(file, _, name): (bool, String, String)| {
        let path = within(folder, &name);
        if file { path } else { path + "/" }
    };
    let mut paths: Vec<Arc<str>> = first.into_iter().map(|order| path(order).into()).collect();
    paths.sort();
    Ok(Children { paths, more, whole: more == 0, unread: None })
}

/// Whether `folder` still contains what the sorted walk `paths` lists in it.
///
/// It is false where a `.gitignore` or `.ignore` in `folder` was written at `since` or later, because what the walk
/// left out may have changed. Where the walk was `denied` the folder, it is unchanged while that lasts. A link and a `.DS_Store` are left out on both
/// sides, as [`children`] leaves them out.
pub(crate) fn unchanged(
    folder: &str,
    (paths, denied): (&[Arc<str>], bool),
    since: std::time::SystemTime,
) -> bool {
    let written = |name: &str| {
        let modified = Path::new(folder).join(name).metadata().and_then(|m| m.modified());
        modified.is_ok_and(|at| at >= since)
    };
    if [".gitignore", ".ignore"].into_iter().any(written) {
        return false;
    }
    let found = match children(Path::new("/"), folder, usize::MAX) {
        Err(why) => return denied && why.kind() == std::io::ErrorKind::PermissionDenied,
        Ok(_) if denied => return false,
        Ok(found) => found,
    };
    let prefix = within(folder, "");
    let start = paths.partition_point(|p| **p <= *prefix);
    let inside = paths[start..].iter().take_while(|p| p.starts_with(&prefix));
    let walked = inside.map(|p| &p[prefix.len()..]).filter(|rest| {
        *rest != ".DS_Store" && !rest.strip_suffix('/').unwrap_or(rest).contains('/')
    });
    walked.eq(found.paths.iter().map(|p| &p[prefix.len()..]))
}

/// The watcher of the workspace's folders.
///
/// A stream waits on `fseventsd` to start, which has taken from milliseconds to over 30 s. [`Watcher::watch`] and
/// [`Watcher::unwatch`] only ask the thread.
///
/// FSEvents does not connect a process to the `fseventsd` that launchd starts again after one dies. Its streams then
/// stay silent without an error, so the watcher fails when the daemon dies.
#[cfg_attr(test, derive(Clone))]
pub struct Watcher {
    requests: std::sync::mpsc::Sender<(std::path::PathBuf, bool)>,
    /// Why the watcher could not start.
    failure: Arc<Mutex<Option<String>>>,
    /// A message for each folder that could not be watched.
    errors: Arc<Mutex<Vec<String>>>,
    /// The requests that the thread has not ended, including the touch after a watch starts.
    backlog: Arc<std::sync::atomic::AtomicUsize>,
    /// The names of the test markers that the watcher has seen, or none where its thread never started.
    #[cfg(test)]
    test_markers_seen: Option<Arc<Mutex<BTreeSet<String>>>>,
}

/// The start of the name of a file that a test writes to learn when the watcher has passed on every earlier change.
///
/// The watcher does not pass on a change to a marker.
#[cfg(test)]
const TEST_MARKER: &str = ".ded-test-marker-";

/// A watcher whose thread never started.
impl Default for Watcher {
    fn default() -> Self {
        let (requests, _) = std::sync::mpsc::channel();
        Watcher {
            requests,
            failure: Arc::default(),
            errors: Arc::default(),
            backlog: Arc::default(),
            #[cfg(test)]
            test_markers_seen: None,
        }
    }
}

impl Watcher {
    /// Requests that the thread watch `folder` and everything in it.
    pub fn watch(&self, folder: &Path) {
        self.backlog.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        _ = self.requests.send((folder.to_path_buf(), true));
    }

    /// Requests that the thread stop watching `folder`.
    pub fn unwatch(&self, folder: &Path) {
        self.backlog.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        _ = self.requests.send((folder.to_path_buf(), false));
    }

    /// Whether the thread has ended every request, or never started.
    #[cfg(test)]
    pub fn is_idle(&self) -> bool {
        self.backlog.load(std::sync::atomic::Ordering::Acquire) == 0 || self.failure().is_some()
    }

    /// Waits until the watcher passes on every earlier change in `folder`, and returns whether it did by `limit`.
    ///
    /// The marker is written again until it is seen, because macOS drops some changes in a new folder.
    #[cfg(test)]
    pub fn flush(&self, folder: &Path, limit: std::time::Duration) -> bool {
        use std::time::{Duration, Instant};
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let began = Instant::now();
        let wait = |until: Duration, done: &dyn Fn() -> bool| {
            while !done() && began.elapsed() < until {
                std::thread::sleep(Duration::from_millis(1));
            }
            done()
        };
        let Some(test_markers_seen) = &self.test_markers_seen else { return false };
        if !wait(limit, &|| self.is_idle()) {
            return false;
        }
        while began.elapsed() < limit && self.failure().is_none() {
            let name = format!("{TEST_MARKER}{}", COUNT.fetch_add(1, Ordering::Relaxed));
            let marker = folder.join(&name);
            if std::fs::write(&marker, "").is_err() {
                return false;
            }
            let until = limit.min(began.elapsed() + Duration::from_secs(1));
            let seen = wait(until, &|| work::lock(test_markers_seen).contains(&name));
            _ = std::fs::remove_file(&marker);
            if seen {
                return true;
            }
        }
        false
    }

    /// Why the watcher could not start, when the workspace is walked every few seconds instead.
    pub fn failure(&self) -> Option<String> {
        work::lock(&self.failure).clone()
    }

    /// Fails the watcher with `why`.
    #[cfg(all(test, unix))]
    pub fn fail(&self, why: &str) {
        *work::lock(&self.failure) = Some(why.to_string());
    }

    /// Collects the message of each folder that could not be watched since the last call.
    pub fn errors(&self) -> Vec<String> {
        std::mem::take(&mut *work::lock(&self.errors))
    }
}

/// A set of folders whose changes a watcher passes on, and the set that it adds each of those folders with a change to.
pub type Interest = (Arc<Mutex<BTreeSet<String>>>, Arc<Mutex<BTreeSet<String>>>);

/// Starts a watcher of no folder yet.
///
/// A folder is named by its absolute path, in the canonical form that FSEvents gives it. A change in a folder that no
/// interest watches is dropped, though it is inside a watched one.
///
/// The empty folder is touched in every interest, so that the workspace is walked again, in these cases.
///
/// - The watcher fails, or fails to start.
/// - `fseventsd` dies, after which the watcher has failed.
/// - A folder's stream goes live.
///
/// FSEvents watches a whole tree whatever the mode, so each folder of the workspace is watched recursively.
pub fn watch(interests: Vec<Interest>, changed: impl Fn() + Send + Sync + 'static) -> Watcher {
    use notify::event::ModifyKind;
    use notify::{EventKind, Watcher as _};
    let (requests, received) = std::sync::mpsc::channel::<(std::path::PathBuf, bool)>();
    let (failure, errors) = (Arc::default(), Arc::default());
    let backlog = Arc::<std::sync::atomic::AtomicUsize>::default();
    #[cfg(test)]
    let test_markers_seen = Arc::<Mutex<BTreeSet<String>>>::default();
    let watcher = Watcher {
        requests,
        failure: Arc::clone(&failure),
        errors: Arc::clone(&errors),
        backlog: Arc::clone(&backlog),
        #[cfg(test)]
        test_markers_seen: Some(Arc::clone(&test_markers_seen)),
    };
    let (changed, interests) = (Arc::new(changed), Arc::new(interests));
    let touch = {
        let (interests, changed) = (Arc::clone(&interests), Arc::clone(&changed));
        move || {
            interests.iter().for_each(|(_, touched)| _ = work::lock(touched).insert(String::new()));
            changed();
        }
    };
    // A change to a folder's permissions is a change of the folder itself. Any other is of an entry in its parent.
    // A folder that is renamed or removed counts as changed too, because the parent of a watched one is not watched.
    let folders = |event: &notify::Event| -> Vec<String> {
        let is_own_change = matches!(
            event.kind,
            EventKind::Modify(ModifyKind::Metadata(_) | ModifyKind::Name(_)) | EventKind::Remove(_)
        );
        let paths = event.paths.iter();
        paths
            .flat_map(|path| {
                let parent = FilePath::from(path.parent().unwrap_or(path)).to_string();
                std::iter::once(parent)
                    .chain(is_own_change.then(|| FilePath::from(path).to_string()))
            })
            .collect()
    };
    let notified = {
        let changed = Arc::clone(&changed);
        move |event: notify::Result<notify::Event>| {
            // inotify reports each read of a file or a folder, which the walk itself makes.
            if event.as_ref().is_ok_and(|event| event.kind.is_access()) {
                return;
            }
            #[cfg(test)]
            if let Ok(event) = &event {
                let names = event.paths.iter().filter_map(|path| path.file_name()?.to_str());
                let seen: Vec<_> =
                    names.filter(|n| n.starts_with(TEST_MARKER)).map(String::from).collect();
                if !seen.is_empty() {
                    work::lock(&test_markers_seen).extend(seen);
                    return;
                }
            }
            let folders: Vec<String> = match &event {
                Ok(event) => folders(event),
                Err(_) => Vec::new(),
            };
            let mut more = false;
            for (watched, touched) in interests.iter() {
                let mut touched = work::lock(touched);
                let count = touched.len();
                match event {
                    Ok(_) => {
                        let watched = work::lock(watched);
                        touched.extend(folders.iter().filter(|f| watched.contains(*f)).cloned());
                    }
                    Err(_) => _ = touched.insert(String::new()),
                }
                more |= touched.len() > count;
            }
            if more {
                changed();
            }
        }
    };
    let spawned = std::thread::Builder::new().name("watcher".into()).spawn({
        let failure = Arc::clone(&failure);
        let touch = touch.clone();
        move || {
            #[cfg(target_os = "macos")]
            {
                let (failure, touch) = (Arc::clone(&failure), touch.clone());
                let died = move || {
                    *work::lock(&failure) = Some("fseventsd stopped".into());
                    touch();
                };
                if let Err(why) =
                    crate::system::fsevents::on_daemon_death(c"com.apple.FSEvents", died)
                {
                    work::lock(&errors).push(format!("Could not watch fseventsd\n{why}"));
                }
            }
            let mut notifier = match notify::recommended_watcher(notified) {
                Ok(notifier) => notifier,
                Err(why) => {
                    *work::lock(&failure) = Some(why.to_string());
                    touch();
                    return;
                }
            };
            for (folder, watching) in received {
                let failed = work::lock(&failure).is_some();
                if failed {
                    // A failed watcher walks the workspace every few seconds in place of watching it.
                } else if !watching {
                    _ = notifier.unwatch(&folder);
                } else if let Err(why) = notifier.watch(&folder, notify::RecursiveMode::Recursive) {
                    let message = format!("Could not watch `{}`\n{why}", FilePath::from(folder));
                    work::lock(&errors).push(message);
                    changed();
                } else {
                    touch();
                }
                backlog.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
            }
        }
    });
    if let Err(why) = spawned {
        *work::lock(&failure) = Some(why.to_string());
        touch();
    }
    watcher
}

/// A row of the tree as it is drawn.
#[derive(Clone)]
pub struct Row {
    pub depth: usize,
    pub item: Item,
}

#[derive(Clone)]
pub enum Item {
    /// The header of a folder of the workspace.
    Section(Arc<Heading>, bool),
    /// A folder.
    Folder(Arc<Heading>, bool),
    File(Arc<str>),
    /// What the rows of a folder leave out, such as the count past a limit or why the folder could not be read.
    Note(Arc<str>),
}

impl Row {
    /// Yields the path of the row's folder or file.
    pub fn path(&self) -> Option<&str> {
        match &self.item {
            Item::Folder(head, _) | Item::Section(head, _) => Some(&head.path),
            Item::File(path) => Some(path),
            Item::Note(_) => None,
        }
    }
}

/// Lays out the rows of the trees of `sections`.
///
/// The rows of a section start with the header of its folder, and a section that `folded` is true of shows only that.
///
/// The note of a folder in `notes` has a row after the folder's files.
pub fn section_rows(
    sections: &[Folder],
    (open, folded): (&impl Fn(&str) -> bool, &impl Fn(&str) -> bool),
    notes: &BTreeMap<String, String>,
) -> Vec<Row> {
    let mut rows = Vec::new();
    for section in sections {
        let open_section = !folded(&section.head.path);
        rows.push(Row { depth: 0, item: Item::Section(Arc::clone(&section.head), open_section) });
        if open_section {
            push_rows(&mut rows, section, 0, open, notes);
        }
    }
    rows
}

fn push_rows(
    rows: &mut Vec<Row>,
    folder: &Folder,
    depth: usize,
    open: &impl Fn(&str) -> bool,
    notes: &BTreeMap<String, String>,
) {
    for inner in &folder.folders {
        let opened = open(&inner.head.path);
        rows.push(Row { depth, item: Item::Folder(Arc::clone(&inner.head), opened) });
        if opened {
            push_rows(rows, inner, depth + 1, open, notes);
        }
    }
    rows.extend(folder.files.iter().map(|f| Row { depth, item: Item::File(f.clone()) }));
    if let Some(note) = notes.get(&folder.head.path) {
        rows.push(Row { depth, item: Item::Note(note.as_str().into()) });
    }
}

/// Collects the paths of the folders that `sections` show open.
///
/// A leading folder contains just the next folder of its row, which the row shows, so the leading folder counts as open.
pub fn expanded(sections: &[Folder], unfolded: impl Fn(&str) -> bool) -> BTreeSet<String> {
    let mut open = BTreeSet::new();
    let mut stack: Vec<&Folder> = sections.iter().collect();
    while let Some(folder) = stack.pop() {
        for inner in &folder.folders {
            open.extend(inner.head.chain.iter().cloned());
            if unfolded(&inner.head.path) {
                open.insert(inner.head.path.clone());
                stack.push(inner);
            }
        }
    }
    open
}

/// Builds a tree for each of `sections`.
pub fn sections(paths: &[Arc<str>], filter: &str, sections: &[Section]) -> Vec<Folder> {
    let tree = |section: &Section| {
        let mut tree = tree_under(paths, filter, &section.path);
        let (name, path) = (section.name.clone(), section.path.clone());
        tree.head = Arc::new(Heading { name, path, chain: Vec::new() });
        tree
    };
    sections.iter().map(tree).collect()
}

/// Builds a tree of the sorted `paths` inside `base`.
///
/// An empty `base` is the root, whose paths are relative, and the paths inside an added folder are absolute.
fn tree_under(paths: &[Arc<str>], filter: &str, base: &str) -> Folder {
    debug_assert!(paths.is_sorted(), "the paths of a tree are sorted");
    let mut root = Folder::default();
    let filter = Filter::new(filter);
    let inside = |path: &Arc<str>| inside(path, base).is_some_and(|rest| filter.matches(rest));
    for path in paths.iter().filter(|p| inside(p)) {
        let mut folder = &mut root;
        for at in ancestors(path).filter(|at| at.len() > base.len()) {
            // Sorted paths keep the paths of a folder together, so a folder already in the tree is the last of its
            // siblings.
            if folder.folders.last().is_none_or(|f| f.head.path != at) {
                let (name, path) = (name(at).to_string(), at.to_string());
                let head = Arc::new(Heading { name, path, chain: Vec::new() });
                folder.folders.push(Folder { head, ..Folder::default() });
            }
            let Some(last) = folder.folders.last_mut() else { break };
            folder = last;
        }
        if !path.ends_with('/') {
            folder.files.push(path.clone());
        }
    }
    sort(&mut root);
    merge(&mut root);
    root
}

fn merge(folder: &mut Folder) {
    for inner in &mut folder.folders {
        while let ([], [_]) = (&inner.files[..], &inner.folders[..]) {
            let last = inner.folders.remove(0);
            let mut chain = inner.head.chain.clone();
            chain.push(inner.head.path.clone());
            let name = format!("{}/{}", inner.head.name, last.head.name);
            let head = Arc::new(Heading { name, path: last.head.path.clone(), chain });
            *inner = Folder { head, ..last };
        }
        merge(inner);
    }
}

fn sort(folder: &mut Folder) {
    folder.folders.sort_by_cached_key(|f| f.head.name.to_lowercase());
    folder.files.sort_by_cached_key(|f| name(f).to_lowercase());
    folder.folders.iter_mut().for_each(sort);
}

/// The words of a filter.
pub struct Filter {
    /// The literals of each word between its stars, without the empty ones.
    words: Vec<Vec<String>>,
}

impl Filter {
    pub fn new(filter: &str) -> Self {
        let filter = filter.to_lowercase();
        let literals =
            |word: &str| word.split('*').filter(|p| !p.is_empty()).map(str::to_string).collect();
        Filter { words: filter.split_whitespace().map(literals).collect() }
    }

    /// Whether `path` contains every word, ignoring case.
    ///
    /// A `*` in a word stands for any run of characters, so the literals around it must appear in order. A word is not
    /// anchored to either end, which keeps `*.rs` as loose as `.rs`.
    pub fn matches(&self, path: &str) -> bool {
        // An ASCII path is compared in place.
        let lower;
        let path = if path.is_ascii() {
            path.as_bytes()
        } else {
            lower = path.to_lowercase();
            lower.as_bytes()
        };
        self.words.iter().all(|literals| {
            let mut rest = path;
            literals.iter().all(|literal| {
                let at = find(rest, literal.as_bytes());
                at.map(|at| rest = &rest[at + literal.len()..]).is_some()
            })
        })
    }
}

/// The fit of a path to a [`Filter`], in which a better fit orders first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Fit {
    /// The words that match only in the path's folders, outside its name.
    pub outside_name: usize,
    /// The words that match in the middle of a part of the path rather than at the start of one.
    pub mid_part: usize,
}

impl Filter {
    /// Whether it has no words.
    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    /// Returns how well `path` fits.
    pub fn fit(&self, path: &str) -> Fit {
        if path.is_ascii() {
            return self.ascii_fit(path.as_bytes());
        }
        let chars: Vec<char> = path.chars().collect();
        let name = chars.iter().rposition(|&c| c == '/').map_or(0, |at| at + 1);
        let mut fit = Fit::default();
        for start in self.places(&chars).into_iter().filter_map(|word| Some(word.first()?.start)) {
            fit.outside_name += usize::from(start < name);
            fit.mid_part += usize::from(!starts_part(&chars, start));
        }
        fit
    }

    /// Scores an ASCII `path` as [`Filter::fit`] does, in place.
    fn ascii_fit(&self, path: &[u8]) -> Fit {
        let name = path.iter().rposition(|&b| b == b'/').map_or(0, |at| at + 1);
        let starts = |at: usize| {
            let Some(before) = at.checked_sub(1).map(|b| path[b]) else { return true };
            !before.is_ascii_alphanumeric()
                || before.is_ascii_lowercase() && path[at].is_ascii_uppercase()
        };
        let mut fit = Fit::default();
        for literals in &self.words {
            let Some(first) = literals.first().map(String::as_bytes) else { continue };
            // A word with a star is placed where its first literal first is, as `matches` places it.
            let mut best: Option<(bool, bool)> = None;
            let mut from = 0;
            while let Some(at) = find(&path[from..], first).map(|at| from + at) {
                let place = (at < name, !starts(at));
                best = Some(best.map_or(place, |b| b.min(place)));
                if place == (false, false) || literals.len() > 1 {
                    break;
                }
                from = at + 1;
            }
            if let Some((outside, mid)) = best {
                fit.outside_name += usize::from(outside);
                fit.mid_part += usize::from(mid);
            }
        }
        fit
    }

    /// Finds the zero-based chars in `path` that its words match.
    ///
    /// A word without a star is placed where it fits best: in the name over the folders, then at the start of a part,
    /// then first. A word with a star is placed as [`Filter::matches`] finds it. A word that `path` does not contain
    /// adds the literals found before the first missing one.
    pub fn positions(&self, path: &str) -> Vec<usize> {
        let chars: Vec<char> = path.chars().collect();
        let mut found: Vec<usize> = self.places(&chars).into_iter().flatten().flatten().collect();
        found.sort_unstable();
        found.dedup();
        found
    }

    /// The chars that the literals of every word match in `chars`, word by word.
    fn places(&self, chars: &[char]) -> Vec<Vec<std::ops::Range<usize>>> {
        let lower: Vec<char> =
            chars.iter().map(|c| c.to_lowercase().next().unwrap_or(*c)).collect();
        let name = chars.iter().rposition(|&c| c == '/').map_or(0, |at| at + 1);
        // Where `literal` starts in `lower` at or after `from`, in order.
        let starts = |from: usize, literal: &[char]| -> Vec<usize> {
            let rest = lower.get(from..).unwrap_or_default();
            let found = rest.windows(literal.len()).enumerate().filter(|(_, w)| *w == literal);
            found.map(|(at, _)| from + at).collect()
        };
        let mut places = Vec::new();
        for literals in &self.words {
            let literals: Vec<Vec<char>> = literals.iter().map(|p| p.chars().collect()).collect();
            let mut word = Vec::new();
            if let [literal] = &literals[..] {
                let best = (starts(0, literal).into_iter())
                    .min_by_key(|&start| (start < name, !starts_part(chars, start), start));
                word.extend(best.map(|start| start..start + literal.len()));
            } else {
                let mut from = 0;
                for literal in &literals {
                    let Some(&start) = starts(from, literal).first() else { break };
                    word.push(start..start + literal.len());
                    from = start + literal.len();
                }
            }
            places.push(word);
        }
        places
    }
}

/// Whether the char at `at` of `chars` starts a part of a path's name.
fn starts_part(chars: &[char], at: usize) -> bool {
    let Some(before) = at.checked_sub(1).map(|b| chars[b]) else { return true };
    let here = chars.get(at).copied().unwrap_or_default();
    !before.is_alphanumeric() || before.is_lowercase() && here.is_uppercase()
}

/// Whether a part of `path` starts with a dot.
pub fn hidden(path: &str) -> bool {
    path.starts_with('.') || path.contains("/.")
}

/// Orders the files `a` and `b` in the tree's order.
///
/// A folder lists its folders before its files. Both are sorted by name ignoring case, and by the name's case last.
pub fn tree_order(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut left, mut right) = (a.split('/').peekable(), b.split('/').peekable());
    while let (Some(x), Some(y)) = (left.next(), right.next()) {
        let file = (left.peek().is_none(), right.peek().is_none());
        let order = (file.0.cmp(&file.1)).then_with(|| cmp_lowered(x, y)).then_with(|| x.cmp(y));
        if order.is_ne() {
            return order;
        }
    }
    a.cmp(b)
}

/// Orders `a` and `b` by their lowercased chars, comparing ASCII bytes in place.
fn cmp_lowered(a: &str, b: &str) -> std::cmp::Ordering {
    if a.is_ascii() && b.is_ascii() {
        return a
            .bytes()
            .map(|b| b.to_ascii_lowercase())
            .cmp(b.bytes().map(|b| b.to_ascii_lowercase()));
    }
    let lowered = |part: &str| part.chars().flat_map(char::to_lowercase).collect::<Vec<_>>();
    lowered(a).cmp(&lowered(b))
}

/// Finds where the lowercase `literal` first starts in `text`, in which an uppercase ASCII letter equals its lowercase.
fn find(text: &[u8], literal: &[u8]) -> Option<usize> {
    let first = literal[0];
    let ends = (text.len() + 1).checked_sub(literal.len())?;
    (0..ends).find(|&at| {
        text[at].to_ascii_lowercase() == first
            && text[at + 1..at + literal.len()]
                .iter()
                .zip(&literal[1..])
                .all(|(a, b)| a.to_ascii_lowercase() == *b)
    })
}
