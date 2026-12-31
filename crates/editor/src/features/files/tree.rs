//! The file tree in the sidebar, and the walks and listings of the workspace's folders that it shows.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use crate::document::doc::binary_start;
use crate::document::reload::{Reread, rereading};
use crate::features::files::peek::{self, Peek};
use crate::features::files::skeleton::Skeleton;
use crate::filetype::{Kind, shared_extension};
use crate::system::Limits;
use crate::system::state::Layout;
use crate::system::work::{self, Outcome, Work};
use crate::window::{Effect, Extension, Paths, Shared, Tabs, Window, thousands};
use crate::workspace::FilePath;
use crate::workspace::file_watch::FileWatcher;
use crate::workspace::files::{self, Folder, Listing};
use crate::workspace::handle::{Change, FolderHandle};
use crate::workspace::{folders, paths};

/// The fewest seconds between walks of a folder that cannot be watched.
pub(crate) const RESCAN: f64 = 2.0;
/// How many lengths of the last walk an unwatched folder waits between walks.
///
/// Walks of a huge folder then take a fifth of the time at most.
pub(crate) const RESCAN_RATIO: f64 = 4.0;
/// Seconds between the listings of an open ignored folder that keeps changing.
pub(crate) const RELIST: f64 = 1.0;
/// The most files and folders of an ignored folder that the tree shows.
///
/// A folder with more is not watched, and is listed again only when it is opened again or an operation in the tree
/// changes the files.
pub(crate) const LIST_SIZE: usize = 10_000;
/// The most files of open tabs that are watched one by one.
pub(crate) const WATCHED_FILES: usize = 10;

/// An open folder that the walk did not enter, and what it contains.
pub(crate) type Contents = (String, files::Children);

/// The open folders of the tree, the folded folders of the workspace and the notes that its rows were laid out for.
pub(crate) type Folds = (BTreeSet<String>, BTreeSet<String>, BTreeMap<String, String>);

/// A filter with the paths that it was matched against and the rows of the matching paths.
pub(crate) type FilterRows = (String, Paths, Vec<files::Row>);

/// The kind of a file in the tree that the start of the file gives.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Start {
    Kind(Option<Kind>),
    Binary,
}

/// The results of a walk.
pub(crate) enum Findings {
    /// The top of each folder, sent before the first walk.
    Glance(files::Listing),
    /// Every path and when the walk began, unless nothing changed, and the open files read again.
    Walk(Option<(files::Listing, SystemTime)>, Reread),
}

/// The files and folders that Go to File searches.
#[derive(Default)]
pub(crate) struct Destinations {
    /// The files and then `folders`. The flag is whether git ignores the path.
    pub(crate) entries: Arc<Vec<(Arc<str>, bool)>>,
    /// The folders that no walk entered.
    pub(crate) folders: Vec<Arc<str>>,
}

/// A file in the tree and the verdict of the file's start.
pub(crate) type Head = (String, Start);

/// The state of the file tree.
#[derive(Default)]
pub(crate) struct FileTree {
    /// The open folders, the folded sections and the place of the Tabs section.
    pub(crate) layout: Layout,
    /// The folders that are open only for the files on screen.
    pub(crate) peek: Peek,
    /// The rows that each section is scrolled by while no filter is typed.
    pub(crate) scrolls: BTreeMap<String, f32>,
    /// The terminal whose name is typed in its row, and the name so far.
    pub(crate) terminal_naming: Option<(crate::focus::ViewId, String)>,
    /// The path of the folder whose row the tree scrolls to once it shows one.
    pub(crate) revealing: Option<FilePath>,
    /// The file whose row of a search was last clicked or entered.
    pub(crate) shown: Option<FilePath>,
    /// The sorted paths of the last walk and of the open ignored folders.
    pub(crate) paths: Paths,
    /// The findings of the last walk.
    pub(crate) listing: files::Listing,
    /// The files and folders of `paths` that Go to File searches.
    pub(crate) destinations: Destinations,
    /// The paths of `paths` that git ignores or that the walk did not enter.
    pub(crate) ignored: BTreeSet<String>,
    /// The ignored folders that the tree shows open.
    pub(crate) open_ignored: BTreeSet<String>,
    /// The files and folders that the last listing found in each folder of `open_ignored`.
    pub(crate) contents: BTreeMap<String, files::Children>,
    /// The folders of `open_ignored` to list again.
    pub(crate) stale: BTreeSet<String>,
    /// When on egui's clock the last listing of each folder of `open_ignored` started.
    pub(crate) list_times: BTreeMap<String, f64>,
    /// The running listing of stale folders, and the folders that it has not sent yet.
    pub(crate) listings: Option<(Work<Contents>, BTreeSet<String>)>,
    /// When on egui's clock the last walk ended.
    pub(crate) walk_ended: f64,
    /// When on egui's clock the running walk started.
    pub(crate) walk_started: f64,
    /// The seconds between walks where the folder cannot be watched.
    pub(crate) rescan: f64,
    pub(crate) walk: Option<Work<Findings>>,
    /// When on the system clock the walk began whose listing is `listing`.
    pub(crate) listing_began: Option<SystemTime>,
    /// The kind that each shown file's first line gives it.
    pub(crate) heads: HashMap<String, (u64, Start)>,
    /// The count of walks that have ended.
    pub(crate) head_walks: u64,
    /// The count of listings of every folder that walks have sent.
    #[cfg(test)]
    pub(crate) walks: u64,
    /// The running read of the first lines of files in the tree, and the files that it reads.
    pub(crate) head_reads: Option<(Work<Head>, BTreeSet<String>)>,
    /// The result of the last walk to end.
    pub(crate) walked: Option<Result<(), String>>,
    /// The editor's mascot that now and then climbs onto the top of the tree.
    pub(crate) skeleton: Skeleton,
    /// The folder's watcher.
    pub(crate) watcher: files::Watcher,
    /// The handle of each folder of the workspace.
    pub(crate) handles: BTreeMap<PathBuf, Arc<FolderHandle>>,
    /// The running check for folders of the workspace that another program renamed.
    pub(crate) handle_check: Option<Work<(PathBuf, Change)>>,
    /// Whether a folder of the workspace may have been renamed since the last check began.
    pub(crate) handle_check_due: bool,
    /// Whether the next walk lists every folder without first checking the folders of `folders_to_check`.
    pub(crate) stirred: bool,
    /// The walked folders where the watcher saw a change since the last walk started.
    ///
    /// The next walk lists every folder only where the entries of one of them changed. Otherwise it only reads the
    /// open files again, as a save in place needs.
    pub(crate) folders_to_check: BTreeSet<String>,
    /// The folders whose changes the watcher passes on.
    pub(crate) watched: Arc<Mutex<BTreeSet<String>>>,
    /// The watched folders where the watcher saw a change since the last frame.
    ///
    /// The empty folder is touched where the watcher failed, which walks the workspace again.
    pub(crate) touched: Arc<Mutex<BTreeSet<String>>>,
    /// The watcher of the latest shown files that are outside every watched folder, such as one outside the workspace.
    pub(crate) file_watcher: FileWatcher,
    /// Whether one of the files of `file_watcher` changed since the last walk started.
    pub(crate) reread_due: bool,
    pub(crate) filter: String,
    /// The id of the filter's text widget.
    pub(crate) filter_id: Option<egui::Id>,
    /// The head of the sidebar while a hue tints it.
    pub(crate) tinted_head: Option<(egui::Rect, ui::Hue)>,
    /// The tree of every path in each folder of the workspace without regard to the filter.
    pub(crate) roots: Option<Vec<Folder>>,
    /// The rows of `roots` and the folds and notes that they show.
    ///
    /// They are none until the tree, the folds or the notes change. Only the rows on screen are drawn.
    pub(crate) rows: Option<(Folds, Vec<files::Row>)>,
    /// The rows of the last filter matched.
    pub(crate) filtered: Option<FilterRows>,
    /// The job that makes the rows of a filter off the frame.
    pub(crate) filter_job: Option<Work<FilterRows>>,
    /// The leading folder of a merged row whose menu a right click opened.
    pub(crate) leading: Option<String>,
}

impl Extension for FileTree {
    fn reconcile(&mut self, window: &mut Window) {
        let suppressed = window.shared.settings.store.state().suppress.mascot;
        self.skeleton.reconcile(&window.ctx, suppressed);
    }

    /// Shows in the status line how far the files are listed and why the folders could not be listed or watched.
    fn status(&mut self, ui: &mut egui::Ui, window: &mut Window, _: &str) -> Option<Effect> {
        let walked_for = ui.input(|i| i.time) - self.walk_started;
        let limits = &window.shared.limits;
        let long = walked_for >= limits.quiet.as_secs_f64();
        if self.walked.is_none() && long && !self.listing.pending.is_empty() {
            ui::hint(ui, "Listing files…");
        } else if self.walked.is_some() && self.listing.full {
            ui::hint(ui, "Too many files to search them all");
        }
        if let Some(Err(why)) = &self.walked {
            ui::hint(ui, &format!("Could not list files: {why}"));
        }
        if let Some(why) = self.watcher.failure() {
            let every = self.rescan.round();
            ui::hint(ui, &format!("Listing files every {every} s: {why}"));
        }
        None
    }
}

impl FileTree {
    /// Collects what the running walk found and starts the next walk.
    ///
    /// The reads of the open files go into the document store, which takes them into the tabs.
    ///
    /// A change in an open ignored folder lists the folder again, and walks it only where a tab shows a file inside.
    pub(crate) fn rescan(&mut self, window: &mut Window) {
        let Window { ctx, tabs, folders, shared, disk_changes, .. } = window;
        let now = ctx.input(|i| i.time);
        for why in self.watcher.errors() {
            shared.toasts.push(Err(why));
        }
        let touched = std::mem::take(&mut *work::lock(&self.touched));
        for folder in &touched {
            for tab in tabs.iter_mut() {
                tab.views.images.touched(folder);
                tab.views.preview.touched();
            }
        }
        disk_changes.extend(touched.iter().cloned());
        let back = ctx.input(|i| i.events.contains(&egui::Event::WindowFocused(true)));
        // The watcher touches the empty folder once it fails, and then no longer reports a rename.
        self.handle_check_due |= back
            || touched.contains("")
            || folders.iter().any(|folder| touched.contains(&*FilePath::from(folder)));
        let shown = &*tabs;
        self.stir(touched, |folder| shown.iter().any(|t| paths::parent(t.path()) == folder));
        let unseen = {
            let watched = work::lock(&self.watched);
            let mut unseen = unwatched(tabs, &watched);
            let excludes = self.listing.excludes.keys();
            unseen.extend(excludes.filter(|f| !watched.contains(paths::parent(f))).cloned());
            unseen
        };
        self.file_watcher.watch(unseen, ctx);
        if self.file_watcher.take_changed() {
            self.reread_due = true;
            let files = tabs.docs().map(|doc| paths::parent(doc.path()).to_owned());
            disk_changes.extend(files);
        }
        let walking = self.walk.is_some();
        for findings in self.walk.as_mut().map(Work::take).unwrap_or_default() {
            let (whole, reread) = match findings {
                Findings::Walk(whole, reread) => (whole, reread),
                Findings::Glance(listing) => {
                    self.list(listing, folders);
                    ctx.request_repaint_after(shared.limits.quiet);
                    continue;
                }
            };
            if let Some((listing, began)) = whole {
                self.list(listing, folders);
                self.listing_began = Some(began);
                #[cfg(test)]
                {
                    self.walks += 1;
                }
            }
            tabs.documents.reread = Some(reread);
        }
        self.end_walk(ctx, now);
        // The next walk starts once the frame has taken these reads into the tabs, so that it reads their stamps.
        if walking || !self.walk_due(now) {
            return;
        }
        let checks = self.checks(folders);
        let (paths, unread) = (Arc::clone(&self.paths), self.listing.unread.clone());
        let excludes = self.listing.excludes.clone();
        let reread = rereading(ctx, tabs, folders);
        let folders = folders.to_vec();
        let first = self.listing_began.is_none();
        let max = shared.limits.walk_paths;
        let walk = Work::start(ctx, None, move |job| {
            let unchanged = |(checked, since): (BTreeSet<String>, SystemTime)| {
                let same = |folder: &String| {
                    let denied = unread.get(folder) == Some(&files::Unread::Denied);
                    files::unchanged(folder, (&paths, denied), since)
                };
                files::excludes_unchanged(&excludes) && checked.iter().all(same)
            };
            if checks.is_some_and(unchanged) {
                job.send(Findings::Walk(None, reread()));
                return Ok(());
            }
            let began = SystemTime::now();
            let stop = || job.cancelled();
            if first {
                job.send(Findings::Glance(list_all(&folders, |f| files::list(f, 0, &stop))?));
            }
            let listing = list_all(&folders, |f| files::list(f, max, &stop))?;
            job.send(Findings::Walk(Some((listing, began)), reread()));
            Ok(())
        });
        (self.walk_started, self.walk) = (now, Some(walk));
    }

    /// Marks the folders of `touched` to be walked or listed again.
    ///
    /// An open ignored folder is walked too only where `opened` says that a tab is open on a file inside, or where
    /// the folder contains an `info/exclude`.
    pub(crate) fn stir(&mut self, touched: BTreeSet<String>, opened: impl Fn(&str) -> bool) {
        for folder in touched {
            if self.contents.contains_key(&folder) {
                let mut excludes = self.listing.excludes.keys();
                self.stirred |= opened(&folder) || excludes.any(|f| paths::parent(f) == folder);
                self.stale.insert(folder);
            } else {
                self.folders_to_check.insert(folder);
            }
        }
    }

    /// Picks the folders of `folders_to_check` for the next walk.
    ///
    /// - Something besides the watcher stirred the tree, or the folder is due a walk where it cannot be watched.
    /// - No walk has listed every folder yet.
    /// - A folder is neither one of `folders` nor a folder that the last walk entered, as the empty folder of a
    ///   watcher's failure is not.
    fn checks(&mut self, folders: &[PathBuf]) -> Option<(BTreeSet<String>, SystemTime)> {
        let (folders_to_check, stirred) =
            (std::mem::take(&mut self.folders_to_check), std::mem::take(&mut self.stirred));
        self.reread_due = false;
        let since = self.listing_began.filter(|_| !stirred)?;
        let listing = &self.listing;
        let walked = |folder: &String| {
            listing.entered(folder)
                || folders.iter().any(|f| f.as_path() == std::path::Path::new(folder.as_str()))
        };
        folders_to_check.iter().all(walked).then_some((folders_to_check, since))
    }

    /// Keeps `listing` as the findings of the last walk of `folders`.
    ///
    /// A folder that the walk entered no longer needs a listing of its own.
    pub(crate) fn list(&mut self, mut listing: files::Listing, folders: &[PathBuf]) {
        if listing != self.listing {
            // Find in Workspace searches again once it is given other files.
            if listing.files == self.listing.files {
                listing.files = Arc::clone(&self.listing.files);
            }
            self.listing = listing;
            self.contents.retain(|folder, _| !self.listing.entered(folder));
            self.open_ignored.retain(|folder| !self.listing.entered(folder));
            self.stale.retain(|folder| !self.listing.entered(folder));
            self.list_times.retain(|folder, _| !self.listing.entered(folder));
            _ = self.merge_paths(folders);
        }
    }

    /// Ends the running walk and lengthens the wait for the next where the folder is not watched.
    pub(crate) fn end_walk(&mut self, ctx: &egui::Context, now: f64) {
        if let Some(outcome) = self.walk.as_ref().and_then(Work::outcome) {
            self.walked = Some(match outcome {
                Outcome::Failed(why) => Err(why.clone()),
                _ => Ok(()),
            });
            (self.walk, self.walk_ended) = (None, now);
            self.rescan = RESCAN.max(RESCAN_RATIO * (now - self.walk_started));
            self.head_walks += 1;
            if self.stirred || self.reread_due || !self.folders_to_check.is_empty() {
                ctx.request_repaint();
            } else if self.watcher.failure().is_some() {
                ctx.request_repaint_after(Duration::from_secs_f64(self.rescan));
            }
        }
    }

    /// Returns whether a walk starts at `now`.
    pub(crate) fn walk_due(&mut self, now: f64) -> bool {
        let rescan = if self.watcher.failure().is_none() { f64::INFINITY } else { self.rescan };
        self.stirred |= now - self.walk_ended >= rescan;
        self.walk.is_none()
            && (self.stirred || self.reread_due || !self.folders_to_check.is_empty())
    }

    /// Merges the paths of the last walk and open ignored folders and watches them.
    ///
    /// The workspace's own `folders` and the folder of each `info/exclude` in them are watched too. It returns whether the paths changed, which drops the tree.
    pub(crate) fn merge_paths(&mut self, folders: &[PathBuf]) -> bool {
        let inside = self.contents.values().flat_map(|c| &c.paths);
        let mut paths: Vec<Arc<str>> =
            self.listing.paths.iter().chain(inside.clone()).cloned().collect();
        paths.sort();
        paths.dedup();
        let inside = inside.map(|path| path.to_string());
        self.destinations = self.find_destinations();
        let left_out = self.listing.ignored.iter().chain(&self.listing.pending);
        self.ignored = left_out.cloned().chain(inside).collect();
        let walked = self.listing.paths.iter().filter(|p| !self.listing.ignored.contains(&***p));
        // A folder listed in part is not watched.
        let whole = self
            .contents
            .iter()
            .filter(|(_, c)| c.whole || c.unread.is_some())
            .map(|(f, _)| &f[..]);
        let shown = walked.filter_map(|p| p.strip_suffix('/')).chain(whole);
        let added = folders.iter().map(|f| FilePath::from(f).to_string());
        let watched = std::iter::once(String::new()).chain(added);
        let excludes = self.listing.excludes.keys().map(|file| paths::parent(file));
        let excludes = excludes.filter(|at| folders.iter().any(|f| Path::new(at).starts_with(f)));
        let watched = watched.chain(shown.chain(excludes).map(str::to_string)).collect();
        *work::lock(&self.watched) = watched;
        let changed = paths != *self.paths;
        if changed {
            (self.paths, self.roots) = (Arc::new(paths), None);
        }
        changed
    }

    /// Collects what Go to File searches.
    ///
    /// The files of an open folder that no walk entered are among them. An ignored folder does not give its own folders.
    fn find_destinations(&self) -> Destinations {
        let Listing { files, pending, .. } = &self.listing;
        let mut folders: Vec<Arc<str>> = pending.iter().map(|p| Arc::from(p.as_str())).collect();
        if folders.is_empty() && self.contents.is_empty() {
            return Destinations { entries: Arc::clone(files), folders };
        }
        let mut entries = files.to_vec();
        for (folder, children) in &self.contents {
            let ignored = self.listing.ignores(&format!("{folder}/"));
            let (inner, files): (Vec<_>, Vec<_>) =
                children.paths.iter().cloned().partition(|path| path.ends_with('/'));
            if !ignored {
                folders.extend(inner);
            }
            entries.extend(files.into_iter().map(|path| (path, ignored)));
        }
        entries.extend(folders.iter().map(|path| (Arc::clone(path), false)));
        Destinations { entries: Arc::new(entries), folders }
    }

    /// Keeps `open_ignored` to the ignored folders that `tree` shows open and lists new ones.
    ///
    /// A folder that is shut again forgets its paths and is no longer watched. It returns whether the paths changed.
    pub(crate) fn sync_open_ignored(
        &mut self,
        ctx: &egui::Context,
        tree: &[Folder],
        folders: &[PathBuf],
        shared: &mut Shared,
    ) -> bool {
        let open = files::expanded(tree, |folder| self.is_open(folder));
        let open: BTreeSet<String> =
            open.into_iter().filter(|f| self.ignored.contains(&format!("{f}/"))).collect();
        if open == self.open_ignored {
            return false;
        }
        let shut = self.contents.len();
        self.contents.retain(|folder, _| open.contains(folder));
        self.stale.retain(|folder| open.contains(folder));
        self.list_times.retain(|folder, _| open.contains(folder));
        self.stale.extend(open.iter().filter(|f| !self.contents.contains_key(*f)).cloned());
        self.open_ignored = open;
        let changed = self.contents.len() != shut && self.merge_paths(folders);
        self.relist(ctx, folders, shared) || changed
    }

    /// Collects what the running listing of ignored folders found and starts one of the stale folders.
    pub(crate) fn relist(
        &mut self,
        ctx: &egui::Context,
        folders: &[PathBuf],
        shared: &mut Shared,
    ) -> bool {
        let mut found = false;
        if let Some((work, waiting)) = &mut self.listings {
            for (folder, children) in work.take() {
                waiting.remove(&folder);
                if !self.open_ignored.contains(&folder) {
                    continue;
                }
                // A folder opened for the first time that contains just one folder opens that one too.
                if !self.contents.contains_key(&folder)
                    && let [only] = &children.paths[..]
                    && let Some(inner) = only.strip_suffix('/')
                {
                    let layout = &mut self.layout.unfolded;
                    let peeks = !layout.contains(&folder) && self.peek.folders.contains(&folder);
                    let folders = if peeks { &mut self.peek.folders } else { layout };
                    folders.insert(inner.to_string());
                }
                self.contents.insert(folder, children);
                found = true;
            }
            if let Some(outcome) = work.outcome() {
                // A folder that the deadline cut off shows nothing and is not watched, until it is opened again.
                for folder in std::mem::take(waiting) {
                    if *outcome == Outcome::TimedOut {
                        let label = folders::label(folders, &folder);
                        let late =
                            format!("`{label}` took over {:?} to list", shared.limits.background);
                        shared.toasts.push(Err(late));
                    }
                    if self.open_ignored.contains(&folder) {
                        self.contents.insert(folder, files::Children::default());
                        found = true;
                    }
                }
                self.listings = None;
            }
        }
        let changed = found && self.merge_paths(folders);
        if self.listings.is_some() || self.stale.is_empty() {
            return changed;
        }
        // A folder listed less than `RELIST` seconds ago waits.
        let now = ctx.input(|i| i.time);
        let since =
            |folder: &String| self.list_times.get(folder).map_or(f64::INFINITY, |t| now - t);
        let (ready, waiting): (BTreeSet<String>, _) =
            self.stale.iter().cloned().partition(|f| since(f) >= RELIST);
        if let Some(wait) = waiting.iter().map(|f| RELIST - since(f)).reduce(f64::min) {
            ctx.request_repaint_after(Duration::from_secs_f64(wait.max(0.0)));
        }
        if ready.is_empty() {
            return changed;
        }
        self.stale = waiting;
        self.list_times.extend(ready.iter().map(|f| (f.clone(), now)));
        let due = ready.clone();
        let deadline = Some(shared.limits.background);
        let work = Work::start(ctx, deadline, move |job| {
            for folder in due {
                let children = files::children(std::path::Path::new("/"), &folder, LIST_SIZE)
                    .unwrap_or_else(|why| files::Children::failed(&why));
                if !job.send((folder, children)) {
                    break;
                }
            }
            Ok(())
        });
        self.listings = Some((work, ready));
        changed
    }

    /// Lists every open ignored folder again as soon as no listing runs.
    pub(crate) fn restale(&mut self) {
        self.stale.extend(self.contents.keys().cloned());
        self.list_times.clear();
    }

    /// Rebuilds `tree`'s rows where it is `fresh` or the open or folded folders changed since.
    ///
    /// It returns the rows that each section then scrolls by where the peeked folders changed.
    pub(crate) fn build_rows(&mut self, tree: &[Folder], fresh: bool) -> BTreeMap<String, f32> {
        let open = self.layout.unfolded.union(&self.peek.folders).cloned().collect();
        let folds = (open, self.layout.folded.clone(), self.notes());
        let peeked = std::mem::take(&mut self.peek.changed);
        let mut scrolls = BTreeMap::new();
        if fresh || self.rows.as_ref().is_none_or(|(built, _)| *built != folds) {
            let open = |path: &str| self.is_open(path);
            let folded = |path: &str| self.layout.folded.contains(path);
            let rows = files::section_rows(tree, (&open, &folded), &folds.2);
            if let Some((_, old)) = self.rows.as_ref().filter(|_| peeked) {
                scrolls = peek::steady_scrolls((old, &rows), &self.scrolls);
            }
            self.rows = Some((folds, rows));
        }
        scrolls
    }

    /// Returns the rows that the tree shows.
    pub(crate) fn shown_rows(&self) -> &[files::Row] {
        let filtering = !self.filter.trim().is_empty();
        let filtered = self.filtered.as_ref().filter(|_| filtering).map(|(_, _, rows)| rows);
        let every = self.rows.as_ref().map(|(_, rows)| rows);
        filtered.or(every).map_or(&[], Vec::as_slice)
    }

    /// Whether the folder `path` may not be read.
    pub(crate) fn denied(&self, path: &str) -> bool {
        let children = self.contents.get(path).and_then(|children| children.unread.as_ref());
        children.or_else(|| self.listing.unread.get(path)) == Some(&files::Unread::Denied)
    }

    /// Collects what the rows of each folder leave out.
    fn notes(&self) -> BTreeMap<String, String> {
        let unread = self.listing.unread.iter();
        let mut notes: BTreeMap<_, _> =
            unread.map(|(p, why)| (p.clone(), why.to_string())).collect();
        for (folder, children) in &self.contents {
            let more = || format!("and {} more", thousands(children.more));
            let note = children
                .unread
                .as_ref()
                .map(ToString::to_string)
                .or_else(|| (children.more > 0).then(more));
            notes.extend(note.map(|note| (folder.clone(), note)));
        }
        notes
    }

    /// Collects the rows that the running job matched and matches the filter typed since.
    ///
    /// The filter matches within `sections`. One job runs at a time.
    pub(crate) fn match_filter(&mut self, ctx: &egui::Context, sections: Vec<folders::Section>) {
        if let Some(rows) = work::poll(&mut self.filter_job).0.pop() {
            self.filtered = Some(rows);
        }
        let current = |(filter, paths, _): &FilterRows| {
            *filter == self.filter && Arc::ptr_eq(paths, &self.paths)
        };
        if self.filter_job.is_some() || self.filtered.as_ref().is_some_and(current) {
            return;
        }
        let (filter, paths, notes) = (self.filter.clone(), Arc::clone(&self.paths), self.notes());
        self.filter_job = Some(Work::start(ctx, None, move |job| {
            let tree = files::sections(&paths, &filter, &sections);
            // A filter opens every folder that it narrows.
            let rows = files::section_rows(&tree, (&|_: &str| true, &|_: &str| false), &notes);
            job.send((filter, paths, rows));
            Ok(())
        }));
    }

    /// Classifies the file `path` by its name or the start of its text.
    ///
    /// A file is read where the name does not decide the kind, or where several languages share the extension. A file
    /// whose start is not read yet, or was read before the last walk, is added to `unread`.
    pub(crate) fn start(&self, path: &str, unread: &mut BTreeSet<String>) -> Start {
        if !shared_extension(path)
            && let Some(kind) = Kind::detect(path, "")
        {
            return Start::Kind(Some(kind));
        }
        let head = self.heads.get(path);
        if head.is_none_or(|(walks, _)| *walks < self.head_walks) {
            unread.insert(path.to_string());
        }
        head.map_or(Start::Kind(None), |(_, start)| *start)
    }

    /// Collects the kinds that the running read found and starts a read of `unread`.
    ///
    /// A file keeps the kind from the last read until the next.
    pub(crate) fn read_heads(
        &mut self,
        ctx: &egui::Context,
        unread: BTreeSet<String>,
        limits: &Limits,
    ) {
        if let Some((work, _)) = &mut self.head_reads {
            for (path, start) in work.take() {
                self.heads.insert(path, (self.head_walks, start));
            }
            if work.outcome().is_some() {
                // A file that the deadline cut off is not read again until the next walk.
                for path in self.head_reads.take().map(|(_, reading)| reading).unwrap_or_default() {
                    let unread = (self.head_walks, Start::Kind(None));
                    self.heads.entry(path).or_insert(unread).0 = self.head_walks;
                }
            }
        }
        if self.head_reads.is_some() || unread.is_empty() {
            return;
        }
        let paths = unread.clone();
        let work =
            Work::start(ctx, Some(limits.background), move |job| {
                for path in paths {
                    // A file is not text by the same bytes as it opens as its bytes.
                    let start = files::start(path.as_ref()).map_or(Start::Kind(None), |bytes| {
                        match binary_start(&bytes) {
                            true => Start::Binary,
                            false => Start::Kind(Kind::detect(&path, &files::start_text(bytes))),
                        }
                    });
                    if !job.send((path, start)) {
                        break;
                    }
                }
                Ok(())
            });
        self.head_reads = Some((work, unread));
    }

    /// Opens the folder `path` of the workspace folder `section`, and scrolls the tree to its row once the row shows.
    pub(crate) fn reveal(&mut self, path: FilePath, section: &str) {
        self.layout.folded.remove(section);
        let inside = paths::ancestors(&path).filter(|at| at.len() > section.len());
        let inside: Vec<String> = inside.map(str::to_string).collect();
        self.layout.unfolded.extend(inside);
        if path != section {
            self.layout.unfolded.insert(path.to_string());
        }
        self.revealing = Some(path);
    }

    /// Opens a handle that finds the workspace folder `folder` again after a rename.
    pub(crate) fn track(&mut self, folder: &Path) {
        if let Some(handle) = FolderHandle::open(folder) {
            self.handles.insert(folder.to_path_buf(), Arc::new(handle));
        }
    }

    /// Collects the old and the new path of each workspace folder that another program renamed.
    ///
    /// The check runs off the frame, and only after a change to one of the folders or once the window comes to the front.
    pub(crate) fn find_moved(&mut self, ctx: &egui::Context) -> Vec<(PathBuf, PathBuf)> {
        let mut moved = Vec::new();
        for (folder, change) in work::poll(&mut self.handle_check).0 {
            match change {
                Change::Moved(to) => moved.push((folder, to)),
                Change::Replaced(handle) => {
                    if let Some(old) = self.handles.get_mut(&folder) {
                        *old = handle;
                    }
                }
            }
        }
        if self.handle_check.is_none() && std::mem::take(&mut self.handle_check_due) {
            let handles = self.handles.clone();
            self.handle_check = Some(Work::start(ctx, None, move |job| {
                for (folder, handle) in handles {
                    if let Some(change) = handle.check(&folder) {
                        job.send((folder, change));
                    }
                }
                Ok(())
            }));
        }
        moved
    }

    /// Moves what the tree keeps of the workspace folders under `from` to `to`, so that the rows stay until the next walk.
    ///
    /// The open ignored folders are listed again.
    pub(crate) fn relocate(&mut self, from: &str, to: &str, folders: &[PathBuf]) {
        let inside = |p: &str| paths::under(p, from);
        let moved = |p: String| paths::relocated(&p, from, to).unwrap_or(p);
        self.layout.folded =
            std::mem::take(&mut self.layout.folded).into_iter().map(moved).collect();
        let scrolls = std::mem::take(&mut self.scrolls).into_iter();
        self.scrolls = scrolls.map(|(folder, rows)| (moved(folder), rows)).collect();
        self.open_ignored.retain(|p| !inside(p));
        self.contents.retain(|p, _| !inside(p));
        self.stale.retain(|p| !inside(p));
        self.list_times.retain(|p, _| !inside(p));
        self.listing.relocate(from, to);
        let handles = std::mem::take(&mut self.handles).into_iter();
        let handles = handles.map(|(folder, handle)| {
            let moved = FilePath::from(&folder).relocated(from, to).map(PathBuf::from);
            (moved.unwrap_or(folder), handle)
        });
        self.handles = handles.collect();
        _ = self.merge_paths(folders);
    }

    /// Forgets the workspace folder `path` and walks those that are left.
    pub(crate) fn forget_folder(&mut self, path: &str, folders: &[PathBuf]) {
        let inside = |p: &str| paths::under(p, path);
        self.handles.remove(Path::new(path));
        self.layout.unfolded.retain(|p| !inside(p));
        self.layout.folded.remove(path);
        self.peek.relocate(|p| (!inside(p)).then(|| p.to_string()));
        self.open_ignored.retain(|p| !inside(p));
        self.contents.retain(|p, _| !inside(p));
        self.stale.retain(|p| !inside(p));
        self.list_times.retain(|p, _| !inside(p));
        self.listing.paths.retain(|p| !inside(p));
        self.listing.ignored.retain(|p| !inside(p));
        self.listing.pending.retain(|p| !inside(p));
        self.listing.unread.retain(|p, _| !inside(p));
        Arc::make_mut(&mut self.listing.files).retain(|(p, _)| !inside(p));
        _ = self.merge_paths(folders);
        (self.roots, self.revealing) = (None, None);
        // A walk under way lists the folder still, so it gives way to one of the folders that are left.
        (self.walk, self.stirred) = (None, true);
    }

    /// Locates the row among `rows` that shows the folder that is being revealed.
    ///
    /// A folder's row shows the folder, as does a row that the folder leads. It returns none until such a row shows.
    pub(crate) fn revealed_in(&self, rows: &[files::Row]) -> Option<usize> {
        let path = self.revealing.as_deref()?;
        let shows = |row: &files::Row| match &row.item {
            files::Item::Section(head, _) | files::Item::Folder(head, _) => {
                head.path == path || head.chain.iter().any(|leading| leading == path)
            }
            _ => false,
        };
        rows.iter().position(shows)
    }
}

/// Lists each of `folders` with `list` and notes those that fail.
///
/// It fails only where every folder does.
fn list_all(
    folders: &[PathBuf],
    list: impl Fn(&Path) -> Result<files::Listing, String>,
) -> Result<files::Listing, String> {
    let mut listing = files::Listing::default();
    let mut failure = None;
    for folder in folders {
        let base = FilePath::from(folder);
        match list(folder) {
            Ok(found) => listing.add(found, &base),
            Err(why) => {
                listing.unread.insert(base.to_string(), files::Unread::Failed(why.clone()));
                failure = Some(why);
            }
        }
    }
    match failure {
        Some(why) if listing.unread.len() >= folders.len() && listing.paths.is_empty() => Err(why),
        _ => Ok(listing),
    }
}

/// Picks at most [`WATCHED_FILES`] of the latest shown files of `tabs` whose folders are not in `watched`.
fn unwatched(tabs: &Tabs, watched: &BTreeSet<String>) -> Vec<FilePath> {
    let visible = tabs.panes().iter().filter_map(|pane| pane.active_tab());
    let recent = tabs.recent.iter().filter_map(|&view| tabs.tab_by_id(view));
    let unseen = |path: &str| paths::on_disk(path) && !watched.contains(paths::parent(path));
    let mut files: Vec<FilePath> = Vec::new();
    for tab in visible.chain(recent) {
        let read = tab.doc_id().is_some() || tab.rereads();
        if files.len() < WATCHED_FILES
            && read
            && unseen(tab.path())
            && !files.iter().any(|f| f == tab.path())
        {
            files.push(tab.path().clone());
        }
    }
    files
}
