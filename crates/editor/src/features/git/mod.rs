//! Shows the state of git in the editor and switches branches.
//!
//! - The branch in the status line.
//! - The commit that last changed the caret's line.
//! - The lines that differ from the last commit, in the gutter and in the counts of the status line.
//! - The conflicts of a merge.
//!
//! This module only adds to a file that works without it. Outside a repository, or where git is not installed, it does
//! not show or say anything. Every git command runs as `Work` off the frame. Git runs again only once one of git's
//! own files changed, such as `HEAD` or the index, or when the window comes to the front. Those files are looked at
//! off the frame every few seconds, and less often where git is slow to give the state.

mod changed;
pub(crate) mod compare;
pub(crate) mod diff;
mod layout;
pub(crate) mod page;
pub(crate) mod parse;
mod read;
mod stage;
mod tree;

use std::collections::{HashMap, HashSet};
use std::io::{BufReader, Read as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use ui::code::{CodeEditor, LineKey};
use ui::menu::MenuItem;
use ui::status::git::FileState;

use crate::document::{Doc, DocId};
use crate::filetype::Kind;
use crate::focus::ViewId;
use crate::system::work::{self, Job, Outcome, Stdin, Work};
use crate::system::{Revision, Seen};
use crate::window::{
    Choice, Choices, CodePress, Command, Confirmation, Effect, Extension, Root, Subject,
    SubjectKey, Window,
};
use crate::workspace::{FilePath, paths};

use self::compare::Comparison;
use self::diff::Hunk;
use self::parse::{Blame, Blames, BranchRow, Detail};
pub(crate) use self::read::State;
use self::read::{Query, Texts, Version};

/// The least time between two looks at the files of a repository that say whether git must run again.
const POLL: Duration = Duration::from_secs(2);

/// The wait between two looks as a multiple of git's last time.
///
/// A large repository whose status is slow is polled less often, as a large folder is listed less often.
const POLL_RATIO: u32 = 4;

/// The labels of a conflict's key, in the order of its menu.
const ACCEPT: [&str; 3] = ["Accept Current", "Accept Incoming", "Accept Both"];

/// The folders of a work tree that git finds.
type Found = (PathBuf, PathBuf, PathBuf);

/// The marker lines of a conflict that is being read.
type Open = (usize, Option<usize>, Option<usize>);

/// A repository that git found from the folder of a file that is shown.
struct Repo {
    /// The top of the work tree.
    top: PathBuf,
    /// The git folder of the work tree.
    git_dir: PathBuf,
    /// The state that git gave last.
    state: Option<Arc<State>>,
    state_query: Option<Work<Arc<State>>>,
    /// Whether git's files changed since the running ask for the state started.
    stale: bool,
    /// Whether files of the work tree changed since the running ask for the state started.
    ///
    /// Such a change asks git again only once the wait of the last ask is over, since a build may write many files.
    touched: bool,
    /// When the running ask for the state started.
    asked_at: Instant,
    /// The work that looks at git's files and sends the times that they were written at, only where those changed.
    watching: Work<Vec<Option<SystemTime>>>,
    /// The wait of at least [`POLL`] milliseconds between two looks of `watching`.
    wait: Arc<AtomicU64>,
    /// The upstream that `watching` looks at.
    upstream: Arc<Mutex<Option<String>>>,
    /// Counts the states that git gave and that differ from the one before.
    revision: Revision,
}

/// The texts that git has for an open file, and what the file's text differs from them by.
#[derive(Default)]
struct Base {
    /// The revision of the repository that the texts were read at.
    read_at: Seen<Revision>,
    texts: Option<Texts>,
    reading: Option<Work<Texts>>,
    /// The hunks from the last commit to the index.
    staged: Vec<Hunk>,
    /// The version of the document that `compared` was found for.
    diffed: Option<i32>,
    compared: Option<Arc<Comparison>>,
    /// The hunks from the index to the text.
    hunks: Arc<Vec<Hunk>>,
    /// The changes that the gutter marks.
    changes: Arc<Vec<ui::code::Change>>,
    /// The commit of each line of the index's text.
    blames: Option<Blames>,
    blaming: Option<Work<Blames>>,
    /// The commit of the head that `blames` was last asked at.
    blamed: Option<String>,
}

impl Base {
    /// Reads the index's text if git has the file there and its size is within the limit.
    fn index(&self) -> Option<&Arc<compare::Source>> {
        match &self.texts.as_ref()?.index {
            Version::Text(text) => Some(text),
            _ => None,
        }
    }

    /// Takes `texts`, and drops what was found from the texts before where they differ.
    fn take(&mut self, texts: Texts) {
        if self.texts.as_ref() == Some(&texts) {
            return;
        }
        let blamed = self.index().map(|index| index.text.clone());
        self.staged = match (texts.head.text(), texts.index.text()) {
            (Ok(head), Ok(index)) => head.hunks(&index),
            _ => Vec::new(),
        };
        (self.texts, self.diffed) = (Some(texts), None);
        if self.index().map(|index| &index.text) != blamed.as_ref() {
            (self.blames, self.blaming, self.blamed) = (None, None, None);
        }
    }

    /// Compares `doc` with the texts where either changed since the last look.
    fn compare(&mut self, doc: &Doc) {
        if self.diffed == Some(doc.version()) {
            return;
        }
        let Some(texts) = &self.texts else { return };
        self.diffed = Some(doc.version());
        (self.compared, self.hunks, self.changes) = Default::default();
        let (Ok(head), Ok(index)) = (texts.head.text(), texts.index.text()) else { return };
        let text = Arc::new(compare::Source::new(doc.text().to_string()));
        let compared = Comparison::new(head, index, text, &self.staged);
        let unstaged = compared.chunks.iter().filter(|chunk| !chunk.staged);
        self.hunks = Arc::new(unstaged.map(|chunk| chunk.hunk.clone()).collect());
        self.compared = Some(Arc::new(compared));
    }
}

/// A branch switch in progress.
struct Switch {
    /// The new branch's name.
    name: String,
    /// The repository's top folder.
    top: PathBuf,
    began: Instant,
    /// The percentage of the files written, or none before the first and after the last.
    percentage: Arc<Mutex<Option<u8>>>,
    work: Option<Work<()>>,
}

/// The repositories of the files shown, and what git said of them.
#[derive(Default)]
pub(crate) struct Git {
    /// The top of the repository of each folder that a shown file is in.
    folders: HashMap<PathBuf, Option<PathBuf>>,
    /// The search for the repository of each folder.
    finding: HashMap<PathBuf, Option<Work<Option<Found>>>>,
    repos: HashMap<PathBuf, Repo>,
    bases: HashMap<FilePath, Base>,
    /// The commit that last changed the caret's line in the last frame.
    noted: Option<Arc<Blame>>,
    /// The subject and counts of each commit whose card opened.
    details: HashMap<String, Detail>,
    detailing: Option<Work<(String, Detail)>>,
    /// The branches that the picker lists for the repository of the shown file.
    pub(crate) branches: Option<Vec<BranchRow>>,
    listing: Option<Work<Vec<BranchRow>>>,
    /// The branch switch in progress, if any.
    switching: Option<Switch>,
    /// The conflicts of each document by its version.
    conflicts: HashMap<DocId, (i32, Vec<Conflict>)>,
    /// Whether the window was in front in the last frame.
    front: bool,
    /// The window's limits, as of the last reconcile.
    limits: crate::system::Limits,
    /// Counts the states that git gave across every repository.
    revision: Revision,
    /// The diff that is open.
    pub(crate) diff: page::Diff,
    /// The changed files that were listed last and the key of that list.
    listed: Option<(changed::ListKey, Arc<Vec<changed::Changed>>)>,
    stagings: stage::Stagings,
}

/// A conflict that a merge left in a text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Conflict {
    /// The `<<<<<<<` line, the `=======` line and the `>>>>>>>` line.
    pub(crate) start: usize,
    pub(crate) middle: usize,
    pub(crate) end: usize,
    /// The `|||||||` line of the merge base if the conflict shows one.
    pub(crate) base: Option<usize>,
}

/// Finds the whole conflicts in `text` by their marker lines.
pub(crate) fn conflicts(text: &str) -> Vec<Conflict> {
    let (mut found, mut open): (Vec<Conflict>, Option<Open>) = (Vec::new(), None);
    for (line, content) in text.lines().enumerate() {
        let marked = |mark: &str| {
            content.strip_prefix(mark).is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
        };
        if marked("<<<<<<<") {
            open = Some((line, None, None));
        } else if let Some((start, base, None)) = open.filter(|_| marked("|||||||")) {
            open = Some((start, base.or(Some(line)), None));
        } else if let Some((start, base, None)) = open.filter(|_| content == "=======") {
            open = Some((start, base, Some(line)));
        } else if let Some((start, base, Some(middle))) = open.filter(|_| marked(">>>>>>>")) {
            found.push(Conflict { start, middle, end: line, base });
            open = None;
        }
    }
    found
}

/// The lines that replace `conflict` in `lines` once the action at `pick` of [`ACCEPT`] is taken.
pub(crate) fn accepted<'a>(lines: &[&'a str], conflict: &Conflict, pick: usize) -> Vec<&'a str> {
    let ours = &lines[conflict.start + 1..conflict.base.unwrap_or(conflict.middle)];
    let theirs = &lines[conflict.middle + 1..conflict.end];
    match pick {
        0 => ours.to_vec(),
        1 => theirs.to_vec(),
        _ => ours.iter().chain(theirs).copied().collect(),
    }
}

/// Starts `git` with `args` in `dir`, in an environment that keeps its output plain and never asks for anything.
fn git(dir: &Path, args: &[&str]) -> std::process::Command {
    let mut command = work::command("git", args, dir);
    command
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE");
    // A test's folder is below `TMPDIR`, which may be inside the editor's own repository. Git must not find that
    // repository, since other tests and sessions write to it and wake a window that should be at rest.
    #[cfg(test)]
    command.env("GIT_CEILING_DIRECTORIES", std::env::temp_dir());
    command
}

/// Runs `git` with `args` in `dir` for `job`, and returns what the program printed.
fn run<T>(job: &Job<T>, dir: &Path, args: &[&str]) -> Result<String, String> {
    let mut process = job.spawn(git(dir, args), Stdin::Closed)?;
    let mut printed = Vec::new();
    process.stdout()?.read_to_end(&mut printed).map_err(|e| e.to_string())?;
    process.wait()?;
    Ok(String::from_utf8_lossy(&printed).into_owned())
}

/// Pipes `text` to git so that git does not blame the file on disk.
fn blame<T>(job: &Job<T>, top: &Path, relative: &Path, text: &str) -> Result<Blames, String> {
    let relative = FilePath::from(relative);
    // `--incremental` leaves the file's lines out of the output.
    let args = ["blame", "--incremental", "--contents", "-", "--", &relative];
    let mut process = job.spawn(git(top, &args), Stdin::Bytes(text.as_bytes().to_vec()))?;
    let blames = parse::blames(BufReader::new(process.stdout()?)).map_err(|e| e.to_string())?;
    process.wait()?;
    Ok(blames)
}

/// Switches the repository at `dir` to `branch` for `job`.
///
/// Git first makes `branch` to follow `tracked`, a branch of a remote, where that is given.
/// `reached` is given the percentage of the files written so far, and none once git has written them all.
fn switch(
    job: &Job<()>,
    dir: &Path,
    branch: &str,
    tracked: Option<&str>,
    mut reached: impl FnMut(Option<u8>) + Send + 'static,
) -> Result<(), String> {
    let written = Arc::new(Mutex::new(Vec::<String>::new()));
    let each = {
        let written = Arc::clone(&written);
        Box::new(move |line: String| match parse::progress(&line) {
            Some(percentage) => reached(percentage),
            None => work::lock(&written).push(line),
        }) as Box<dyn FnMut(String) + Send>
    };
    let mut command = match tracked {
        Some(tracked) => git(dir, &["switch", "--progress", "-c", branch, "--track", tracked]),
        None => git(dir, &["switch", "--progress", branch]),
    };
    // Git waits 2 s before it reports progress, though a switch shows sooner than that.
    command.env("GIT_PROGRESS_DELAY", "0");
    let process = job.spawn_logged(command, Stdin::Closed, Some(each))?;
    process.wait().map_err(|why| {
        let lines = work::lock(&written);
        let message = lines.iter().find_map(|line| {
            line.strip_prefix("error: ").or(line.strip_prefix("fatal: ")).map(str::to_string)
        });
        message.unwrap_or(why)
    })
}

/// The times that git's files and the ref of `upstream` were written at.
///
/// A push writes only the ref of the upstream, which leaves the time of `refs/remotes` as it was.
fn stamps(git_dir: &Path, common_dir: &Path, upstream: Option<&str>) -> Vec<Option<SystemTime>> {
    let written = |path: PathBuf| path.metadata().and_then(|m| m.modified()).ok();
    let worktree = ["HEAD", "index", "logs/HEAD", "MERGE_HEAD", "rebase-merge", "rebase-apply"];
    let shared =
        ["config", "info/exclude", "packed-refs", "FETCH_HEAD", "refs/heads", "refs/remotes"];
    let worktree = worktree.into_iter().map(|name| written(git_dir.join(name)));
    let shared = shared.into_iter().map(|name| written(common_dir.join(name)));
    // The upstream may be a branch of a remote or a local one.
    let refs = upstream.into_iter().flat_map(|name| {
        ["refs/remotes", "refs/heads"].map(|folder| written(common_dir.join(folder).join(name)))
    });
    worktree.chain(shared).chain(refs).collect()
}

/// The seconds since the epoch now.
fn now() -> i64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

impl Git {
    /// Looks up the repository around `path`, and starts git's search where its folder is new.
    fn repo_of(&mut self, ctx: &egui::Context, path: &str) -> Option<&mut Repo> {
        self.repo_in(ctx, Path::new(path).parent()?)
    }

    /// Finds the repository that contains `folder`, and starts git's search where the folder is new.
    fn repo_in(&mut self, ctx: &egui::Context, folder: &Path) -> Option<&mut Repo> {
        let top = match self.folders.get(folder) {
            Some(top) => top.clone()?,
            None => {
                self.find(ctx, folder.to_path_buf());
                return None;
            }
        };
        self.repos.get_mut(&top)
    }

    /// Looks up the repository around `path`.
    fn found(&self, path: &str) -> Option<&Repo> {
        self.found_in(Path::new(path).parent()?)
    }

    /// Finds the repository that contains `folder` among those that git has found.
    fn found_in(&self, folder: &Path) -> Option<&Repo> {
        self.repos.get(self.folders.get(folder)?.as_ref()?)
    }

    /// The folder whose repository the status line and the branch picker are of.
    ///
    /// It is the place of the tab shown, or the workspace's first folder where no tab is shown.
    pub(crate) fn place(window: &Window) -> Option<PathBuf> {
        match window.tabs.active_tab() {
            Some(tab) => Some(PathBuf::from(tab.place())).filter(|folder| folder.is_absolute()),
            None => window.folders.first().cloned(),
        }
    }

    /// Whether git has found the repository of `folder`.
    pub(crate) fn tracks_folder(&self, folder: &Path) -> bool {
        self.found_in(folder).is_some()
    }

    /// What git last said of the repository of the file `path`.
    pub(crate) fn state(&self, path: &str) -> Option<&State> {
        self.found(path)?.state.as_deref()
    }

    /// Whether the file `path` is in a repository that git has found.
    pub(crate) fn tracks(&self, path: &str) -> bool {
        self.found(path).is_some()
    }

    /// Starts finding the repository of `folder` with git.
    fn find(&mut self, ctx: &egui::Context, folder: PathBuf) {
        if self.finding.contains_key(&folder) || !folder.is_absolute() {
            return;
        }
        let dir = folder.clone();
        let work = Work::start(ctx, Some(self.limits.background), move |job| {
            let args = ["rev-parse", "--show-toplevel", "--absolute-git-dir", "--git-common-dir"];
            let found = run(job, &dir, &args).ok().and_then(|printed| {
                let mut lines = printed.lines();
                let (top, git_dir) = (PathBuf::from(lines.next()?), PathBuf::from(lines.next()?));
                let common = lines.next().map(|c| dir.join(c)).unwrap_or_else(|| git_dir.clone());
                Some((top, git_dir, dunce::canonicalize(&common).unwrap_or(common)))
            });
            job.send(found);
            Ok(())
        });
        self.finding.insert(folder, Some(work));
    }

    /// Takes what the finds of repositories sent, and starts asking git for the state of each new repository.
    fn take_found(&mut self, ctx: &egui::Context) {
        for (folder, work) in &mut self.finding {
            // The answer may come a frame before the outcome, so it is taken as soon as it comes.
            let (found, outcome) = work::poll(work);
            if found.is_empty() && outcome.is_none() {
                continue;
            }
            *work = None;
            let found = found.into_iter().flatten().last();
            self.folders.insert(folder.clone(), found.as_ref().map(|(top, ..)| top.clone()));
            let Some((top, git_dir, common_dir)) = found else { continue };
            self.repos.entry(top.clone()).or_insert_with(|| {
                let wait = Arc::new(AtomicU64::new(POLL.as_millis() as u64));
                let upstream = Arc::<Mutex<Option<String>>>::default();
                let watching = watch(ctx, &git_dir, &common_dir, wait.clone(), upstream.clone());
                let mut repo = Repo {
                    top,
                    git_dir,
                    state: None,
                    state_query: None,
                    stale: false,
                    touched: false,
                    asked_at: Instant::now(),
                    watching,
                    wait,
                    upstream,
                    revision: Revision::default(),
                };
                repo.ask_state(ctx, &self.limits, Default::default());
                repo
            });
        }
        self.finding.retain(|_, work| work.is_some());
    }

    /// Polls the state of every repository whose files changed, among them the files of `docs`.
    ///
    /// The look at git's files runs off the frame and wakes the window only where they changed, so that a window at rest
    /// stays at rest. Each state that git gives sets the wait between looks to [`POLL_RATIO`] times what it took.
    fn refresh(&mut self, ctx: &egui::Context, docs: &[FilePath], forced: bool) {
        let scope = self.diff.scope.as_ref().map(|scope| scope.path().clone());
        let diffed = scope.and_then(|path| Some(self.known_repo(&path)?.top.clone()));
        for repo in self.repos.values_mut() {
            repo.stale |= !repo.watching.take().is_empty();
            let (states, _) = work::poll(&mut repo.state_query);
            if let Some(state) = states.into_iter().last() {
                work::lock(&repo.upstream).clone_from(&state.status.upstream);
                if !repo.state.as_ref().is_some_and(|last| Arc::ptr_eq(last, &state)) {
                    repo.state = Some(state);
                    repo.revision.bump();
                    self.revision.bump();
                }
                let wait = POLL.max(repo.asked_at.elapsed() * POLL_RATIO);
                repo.wait.store(wait.as_millis() as u64, Ordering::Relaxed);
            }
            let compares = diffed.as_ref() == Some(&repo.top);
            if repo.state_query.is_some() {
                continue;
            }
            repo.stale |= compares && repo.state.as_ref().is_some_and(|state| !state.compares);
            if repo.touched {
                let wait = Duration::from_millis(repo.wait.load(Ordering::Relaxed));
                let left = (wait / 2).saturating_sub(repo.asked_at.elapsed());
                match left.is_zero() {
                    true => repo.stale = true,
                    false => ctx.request_repaint_after(left),
                }
            }
            if repo.stale || forced {
                let docs = docs.iter().filter_map(|path| repo.relative(path)).collect();
                repo.ask_state(ctx, &self.limits, (docs, compares));
            }
        }
    }

    /// Marks each repository around the folders of `touched` as changed on disk.
    fn touch(&mut self, touched: &[String]) {
        // Git's own files are watched apart from the work tree.
        let touched = || touched.iter().filter(|folder| !folder.split('/').any(|n| n == ".git"));
        for repo in self.repos.values_mut() {
            let top = FilePath::from(&repo.top);
            repo.touched |=
                touched().any(|folder| paths::under(folder, &top) || paths::under(&top, folder));
        }
    }

    /// Keeps the comparison of `doc` with git's texts up to date.
    ///
    /// A text past `diff_size` of the limits is not compared, and git's texts of it are not read. Neither is a text that
    /// a codec decodes, because git has the file as it is on disk.
    fn update(&mut self, ctx: &egui::Context, doc: &Doc) -> Option<&Base> {
        let max_size = self.limits.diff_size;
        let path = doc.path().clone();
        if doc.text().len_bytes() > max_size || Kind::codec(&path).is_some() {
            return None;
        }
        let repo = self.repo_of(ctx, &path)?;
        let (revision, top) = (repo.revision, repo.top.clone());
        let (state, relative) = (Arc::clone(repo.state.as_ref()?), repo.relative(&path)?);
        let base = self.bases.entry(path).or_default();
        let (read, _) = work::poll(&mut base.reading);
        if let Some(texts) = read.into_iter().last() {
            base.take(texts);
        }
        if base.read_at.changed(revision) {
            base.reading = None;
            // The state has the texts of the files that were open when it was read.
            match state.texts.get(&relative) {
                Some(texts) => base.take(texts.clone()),
                None => {
                    let (entry, relative) = (state.entry(&relative).cloned(), relative.clone());
                    base.reading = Some(Work::start(ctx, Some(self.limits.background), {
                        move |job| {
                            let file = (relative.as_str(), entry.as_ref());
                            job.send(read::texts(job, &top, file, max_size)?);
                            Ok(())
                        }
                    }));
                }
            }
        }
        if base.diffed != Some(doc.version()) {
            base.compare(doc);
            let entry = state.entry(&relative);
            let marked = base.index().is_some() && !entry.is_some_and(|entry| entry.conflicted);
            let new = base.texts.as_ref().is_some_and(|texts| texts.head == Version::Missing);
            let mut changes = match base.compared.as_ref().filter(|_| marked) {
                Some(compared) => compared.changes(),
                None => Vec::new(),
            };
            // Every line of a new file is staged, so only what changed since is marked.
            changes.retain(|change| !(new && change.staged));
            base.changes = Arc::new(changes);
        }
        Some(base)
    }

    /// The changes that the gutter of the file `path` marks.
    pub(crate) fn changes(&self, path: &str) -> &[ui::code::Change] {
        self.bases.get(path).map_or(&[], |base| &base.changes)
    }

    /// Describes how the file at `path` differs from the last commit.
    pub(crate) fn file_state(&self, path: &str) -> Option<FileState> {
        let repo = self.found(path)?;
        let (state, relative) = (repo.state.as_deref()?, repo.relative(path)?);
        let entry = state.entry(&relative);
        if entry.is_some_and(|entry| entry.conflicted) {
            return Some(FileState::Conflict);
        }
        if entry.is_none() && state.untracked.contains(&relative) {
            return Some(FileState::Untracked);
        }
        let base = self.bases.get(path).filter(|base| entry.is_some() || base.index().is_some());
        let compared = base.and_then(|base| base.compared.as_deref());
        if let Some(compared) = compared.filter(|compared| !compared.chunks.is_empty()) {
            return Some(FileState::Changed {
                added: compared.added,
                removed: compared.removed,
                staged: compared.staged(),
                changes: compared.chunks.len(),
            });
        }
        // A file without lines to compare, such as an image, counts as one change on each side.
        let entry = entry.filter(|entry| entry.staged)?;
        let changes = 1 + usize::from(entry.unstaged);
        Some(FileState::Changed { added: 0, removed: 0, staged: 1, changes })
    }

    /// Describes the last commit that changed line `line` of `doc`.
    ///
    /// Git blames the index's text once for all of its lines, and again only once that text or the head's commit
    /// changes. The hunks find the line in the index, so neither the caret nor an edit asks git for anything.
    pub(crate) fn note(&mut self, ctx: &egui::Context, doc: &Doc, line: usize) -> Option<String> {
        self.noted = self.line_blame(ctx, doc, line);
        let blame = self.noted.as_ref()?;
        Some(format!("{} · {}", blame.author, parse::age(blame.time, now())))
    }

    /// Looks up the commit that last changed line `line` of `doc`, and starts git's blame of the file where it is due.
    fn line_blame(&mut self, ctx: &egui::Context, doc: &Doc, line: usize) -> Option<Arc<Blame>> {
        let hunks = Arc::clone(&self.update(ctx, doc)?.hunks);
        let repo = self.found(doc.path())?;
        let (top, state) = (repo.top.clone(), Arc::clone(repo.state.as_ref()?));
        let commit = &state.status.commit;
        let base = self.bases.get_mut(doc.path())?;
        if base.diffed != Some(doc.version()) {
            return None;
        }
        let (found, _) = work::poll(&mut base.blaming);
        if let Some(blames) = found.into_iter().last() {
            base.blames = Some(blames);
        }
        // The index may still be read for the new state, and its text would then be blamed twice.
        if base.blamed.as_ref() != Some(commit) && base.reading.is_none() {
            base.blamed = Some(commit.clone());
            let text = Arc::clone(base.index()?);
            let relative = Path::new(doc.path()).strip_prefix(&top).ok()?.to_path_buf();
            base.blaming = Some(Work::start(ctx, Some(self.limits.background), move |job| {
                job.send(blame(job, &top, &relative, &text.text)?);
                Ok(())
            }));
        }
        base.blames.as_ref()?.at(diff::old_line(&hunks, line)?).cloned()
    }

    /// Looks up the caret line's commit as a hash, details and a link, and asks git for the details once `opened`.
    pub(crate) fn commit(
        &mut self,
        ctx: &egui::Context,
        path: &str,
        opened: bool,
    ) -> Option<(String, Option<Detail>, Option<String>)> {
        let hash = self.noted.as_ref()?.hash.clone();
        let (details, _) = work::poll(&mut self.detailing);
        self.details.extend(details);
        let top = self.found(path)?.top.clone();
        if opened && !self.details.contains_key(&hash) && self.detailing.is_none() {
            let wanted = hash.clone();
            self.detailing = Some(Work::start(ctx, Some(self.limits.background), move |job| {
                let printed = run(job, &top, &["show", "--numstat", "--format=%s", &wanted])?;
                job.send((wanted, parse::detail(&printed)));
                Ok(())
            }));
        }
        let remote = self.state(path).and_then(|s| s.remote.clone());
        let link = remote.and_then(|url| parse::commit_link(&url, &hash));
        Some((hash.clone(), self.details.get(&hash).cloned(), link))
    }

    /// Lists the branches of the repository of `folder` for the picker.
    pub(crate) fn list_branches(&mut self, ctx: &egui::Context, folder: &Path) {
        let Some(top) = self.found_in(folder).map(|repo| repo.top.clone()) else { return };
        self.branches = None;
        self.listing = Some(Work::start(ctx, Some(self.limits.background), move |job| {
            let args = [
                "for-each-ref",
                "--sort=-committerdate",
                parse::BRANCHES,
                "refs/heads",
                "refs/remotes",
            ];
            job.send(parse::branches(&run(job, &top, &args)?, &top));
            Ok(())
        }));
    }

    /// Switches the repository of `folder` to `branch`.
    ///
    /// For a branch of a remote, such as `origin/spike`, it switches to the local `spike`, or makes one that follows
    /// the remote's where there is none. It does nothing while another switch is running.
    pub(crate) fn switch(&mut self, ctx: &egui::Context, folder: &Path, branch: &str) {
        if self.switching.is_some() {
            return;
        }
        let Some(repo) = self.found_in(folder) else { return };
        let top = repo.top.clone();
        let has_branch = |name: &str, remote: bool| {
            self.branches.iter().flatten().any(|row| row.remote == remote && row.name == name)
        };
        let remote = has_branch(branch, true);
        let name = match remote {
            true => branch.split_once('/').map_or(branch, |(_, name)| name).to_string(),
            false => branch.to_string(),
        };
        let tracked = (remote && !has_branch(&name, false)).then(|| branch.to_string());
        let (dir, to) = (top.clone(), name.clone());
        let percentage = Arc::new(Mutex::new(None));
        let (reached, waking) = (Arc::clone(&percentage), work::Waker::new(ctx));
        let reached = move |percentage| {
            *work::lock(&reached) = percentage;
            waking.wake();
        };
        // A switch has no deadline, because stopping git partway could leave the files of both branches mixed.
        let work = Work::start(ctx, None, move |job| {
            switch(job, &dir, &to, tracked.as_deref(), reached)
                .map_err(|why| format!("Could not switch to `{to}`\n{why}"))
        });
        let began = Instant::now();
        self.switching = Some(Switch { name, top, began, percentage, work: Some(work) });
    }

    /// Whether a branch switch just finished.
    fn take_switched(&mut self, toasts: &mut ui::Toasts) -> bool {
        let Some(switch) = &mut self.switching else { return false };
        let (_, Some(outcome)) = work::poll(&mut switch.work) else { return false };
        let Some(Switch { name, top, .. }) = self.switching.take() else { return false };
        // A `git status` that started during the switch may still report the old branch.
        let repo = self.repos.get_mut(&top);
        match outcome {
            Outcome::Failed(why) => toasts.push(Err(why)),
            _ => {
                if let Some(repo) = repo {
                    repo.state_query = None;
                    if let Some(state) = &mut repo.state {
                        let status = &mut Arc::make_mut(state).status;
                        (status.head, status.behind, status.ahead) = (name, 0, 0);
                    }
                }
            }
        }
        true
    }

    /// Names the branch that the repository at `top` is switching to.
    ///
    /// The percentage of the files written comes with the name, where git has said it.
    fn switching_to(&self, ctx: &egui::Context, top: &Path) -> Option<(&str, Option<u8>)> {
        let switch = self.switching.as_ref().filter(|switch| switch.top == top)?;
        let left = self.limits.quiet.saturating_sub(switch.began.elapsed());
        if !left.is_zero() {
            ctx.request_repaint_after(left);
            return None;
        }
        Some((&switch.name, *work::lock(&switch.percentage)))
    }
}

/// Starts looking at git's files every `wait` milliseconds, sending their times only where those changed.
fn watch(
    ctx: &egui::Context,
    git_dir: &Path,
    common_dir: &Path,
    wait: Arc<AtomicU64>,
    upstream: Arc<Mutex<Option<String>>>,
) -> Work<Vec<Option<SystemTime>>> {
    let (git_dir, common_dir) = (git_dir.to_path_buf(), common_dir.to_path_buf());
    Work::start(ctx, None, move |job| {
        let look = || {
            let upstream = work::lock(&upstream).clone();
            stamps(&git_dir, &common_dir, upstream.as_deref())
        };
        let mut last = look();
        while !job.cancelled() {
            let due = Instant::now() + Duration::from_millis(wait.load(Ordering::Relaxed));
            while !job.cancelled() && Instant::now() < due {
                std::thread::sleep(Duration::from_millis(100));
            }
            let stamped = look();
            if stamped != last && !job.cancelled() {
                job.send(stamped.clone());
                last = stamped;
            }
        }
        Ok(())
    })
}

impl Repo {
    /// The path from the top of the work tree of the file `path`, or none where the file is outside it.
    fn relative(&self, path: &str) -> Option<String> {
        let relative = Path::new(path).strip_prefix(&self.top).ok()?;
        Some(FilePath::from(relative).to_string())
    }

    /// Queries git for the state and the texts of the open files `docs`.
    ///
    /// Every changed file is compared where `compares`.
    fn ask_state(
        &mut self,
        ctx: &egui::Context,
        limits: &crate::system::Limits,
        (docs, compares): (Vec<String>, bool),
    ) {
        (self.stale, self.touched, self.asked_at) = (false, false, Instant::now());
        let query = Query {
            top: self.top.clone(),
            git_dir: self.git_dir.clone(),
            docs,
            compares,
            last: self.state.clone(),
            max_size: limits.diff_size,
            budget: limits.diff_budget,
        };
        let work = Work::start(ctx, Some(limits.background), move |job| read::state(job, &query));
        self.state_query = Some(work);
    }
}

impl Git {
    /// Reads the conflicts in `doc` where git says that the file is in conflict, again after each change of the text.
    fn conflicts_of(&mut self, doc: &Doc) -> &[Conflict] {
        let conflicted = self
            .state(doc.path())
            .is_some_and(|state| state.conflicts.iter().any(|(path, _)| path == doc.path()));
        let (version, max_size) = (doc.version(), self.limits.diff_size);
        let entry = self.conflicts.entry(doc.id()).or_insert((version - 1, Vec::new()));
        if !conflicted {
            entry.1.clear();
        } else if entry.0 != version && doc.text().len_bytes() <= max_size {
            *entry = (version, conflicts(&doc.text().to_string()));
        }
        &entry.1
    }

    /// Lists each file in conflict and the lines where its conflicts start.
    pub(crate) fn conflicted(&self) -> impl Iterator<Item = (&FilePath, &Vec<usize>)> {
        let states = self.repos.values().filter_map(|repo| repo.state.as_deref());
        states.flat_map(|state| state.conflicts.iter().map(|(path, lines)| (path, lines)))
    }

    /// Counts the states that git gave across every repository.
    pub(crate) fn revision(&self) -> Revision {
        self.revision
    }
}

impl Git {
    /// Puts back the index's lines of the change at `k` among the changes of the text of `view`.
    fn revert(&mut self, window: &mut Window, view: ViewId, k: usize) {
        let Some(doc) = window.tabs.doc_in(view) else { return };
        let changes = self.bases.get(doc.path()).map(|base| Arc::clone(&base.changes));
        let Some(change) = changes.and_then(|changes| changes.get(k).cloned()) else { return };
        let rope = doc.text();
        let line = |at: usize| rope.line_to_char(at.min(rope.len_lines()));
        let (start, end) = (line(change.lines.start), line(change.lines.end));
        // Lines that reach the end of a text without a last line end take none after the last of them either.
        let open = end == rope.len_chars()
            && rope.len_chars() > 0
            && rope.char(rope.len_chars() - 1) != '\n';
        let bytes = rope.char_to_byte(start)..rope.char_to_byte(end);
        let mut written: String = change.old.iter().map(|line| format!("{line}\n")).collect();
        if open && !change.lines.is_empty() {
            written.pop();
        }
        if let Some(mut text) = window.tabs.text_mut(view) {
            text.splice(bytes, &written);
            text.set_selection((start, start));
            window.tabs.typed(view);
        }
    }
}

impl Extension for Git {
    /// Reads git's answers and asks git again where its files changed.
    ///
    /// Git runs again at once when the window comes to the front, or after a switch of branch.
    fn reconcile(&mut self, window: &mut Window) {
        self.limits = window.shared.limits;
        let ctx = window.ctx.clone();
        self.take_found(&ctx);
        let front = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        let mut forced = front && !self.front;
        self.front = front;
        forced |= self.take_switched(&mut window.shared.toasts);
        if let Some((Stopping, reply)) = window.modal.take::<Stopping>()
            && reply.choice == Choice::Action
        {
            // Dropping the switch stops git.
            forced |= self.switching.take().is_some();
        }
        let docs: Vec<FilePath> = window.tabs.docs().map(|doc| doc.path().clone()).collect();
        self.touch(&window.disk_changes);
        self.take_staged(window);
        for (from, to) in &window.moves {
            let scope = self.diff.scope.as_ref().zip(to.as_ref());
            if let Some(scope) = scope.and_then(|(scope, to)| scope.relocated(from, to)) {
                self.diff.set(scope);
            }
        }
        self.follow(&window.tabs);
        if let Some(folder) = self.diff.scope.as_ref().and_then(page::Scope::folder) {
            self.repo_in(&ctx, &folder);
        }
        self.refresh(&ctx, &docs, forced);
        if let Some((Discarding, reply)) = window.modal.take::<Discarding>()
            && reply.choice == Choice::Action
        {
            for key in reply.subjects {
                let SubjectKey::Doc(id) = key else { continue };
                let Some(doc) = window.tabs.docs_by_id().find(|(d, _)| *d == id).map(|(_, d)| d)
                else {
                    continue;
                };
                let index = self.bases.get(doc.path()).and_then(Base::index).cloned();
                let Some(index) = index else {
                    continue;
                };
                let view =
                    window.tabs.iter().find(|tab| tab.doc_id() == Some(id)).map(|tab| tab.id());
                if let Some(mut text) = view.and_then(|view| window.tabs.text_mut(view)) {
                    text.replace(ropey::Rope::from_str(&index.text));
                }
            }
        }
        let (rows, _) = work::poll(&mut self.listing);
        if let Some(rows) = rows.into_iter().last() {
            self.branches = Some(rows);
        }
        let open: HashSet<&FilePath> = window.tabs.docs().map(Doc::path).collect();
        self.bases.retain(|path, _| open.contains(path));

        let ids: HashSet<DocId> = window.tabs.docs_by_id().map(|(id, _)| id).collect();
        self.conflicts.retain(|id, _| ids.contains(id));
        // The menu of a folder of the workspace offers its diff only once its repository is known.
        for folder in Git::place(window).into_iter().chain(window.folders.iter().cloned()) {
            self.repo_in(&ctx, &folder);
        }
    }

    /// Marks the lines that differ from the last commit and the conflicts.
    ///
    /// A click on a conflict's key opens its menu, which takes one side or both.
    fn gutter(
        &mut self,
        ui: &mut egui::Ui,
        (_, doc, _): (ViewId, &Doc, usize),
        editor: &mut CodeEditor,
    ) {
        if let Some(base) = self.update(ui.ctx(), doc) {
            editor.changes = Arc::clone(&base.changes);
        }
        for conflict in self.conflicts_of(doc) {
            let mut key = LineKey::new(conflict.start, "Resolve Conflict");
            (key.glyph, key.menu) = (ui::icon::GIT_DIFF, true);
            let accept = ACCEPT.iter().map(|label| MenuItem::new(*label, false)).collect();
            key.actions = vec![accept, vec![MenuItem::new("Next Conflict", false)]];
            editor.keys.retain(|other| other.line != conflict.start);
            editor.keys.push(key);
        }
    }

    /// Reverts a change, accepts a side of a conflict or goes to the next conflict.
    fn pressed(&mut self, window: &mut Window, view: ViewId, code: CodePress) -> Option<Effect> {
        let pressed = code?.0;
        if let Some(k) = pressed.reverted {
            self.revert(window, view, k);
            return None;
        }
        let (line, pick) = pressed.key_action?;
        let doc = window.tabs.doc_in(view)?;
        // Conflicts found in an older text may name lines that the text no longer has.
        let current = self.conflicts.get(&doc.id()).filter(|found| found.0 == doc.version());
        let found = current?.1.clone();
        let at = found.iter().position(|conflict| conflict.start == line)?;
        if pick == ACCEPT.len() {
            let next = found.get(at + 1).or(found.first())?;
            return Some(Effect::Reveal { path: doc.path().clone(), at: (next.start, 0) });
        }
        let text = doc.text().to_string();
        let lines: Vec<&str> = text.split_inclusive('\n').collect();
        let bare: Vec<&str> = lines.iter().map(|l| l.trim_end_matches(['\n', '\r'])).collect();
        let conflict = &found[at];
        let resolved = accepted(&bare, conflict, pick);
        // The resolved lines take the line end of the marker that closed the conflict, or none at the end of the text.
        let ending = &lines[conflict.end][bare[conflict.end].len()..];
        let newline = if ending.is_empty() { "\n" } else { ending };
        let mut written: String = resolved.iter().map(|line| format!("{line}{newline}")).collect();
        if ending.is_empty() {
            written.pop();
        }
        let rope = doc.text();
        let (start, end) = (rope.line_to_char(conflict.start), rope.line_to_char(conflict.end + 1));
        let bytes = rope.char_to_byte(start)..rope.char_to_byte(end);
        let mut text = window.tabs.text_mut(view)?;
        text.splice(bytes, &written);
        text.set_selection((start, start));
        window.tabs.typed(view);
        None
    }

    /// Shows the branch of the repository of [`Git::place`] and the state of the file `path`.
    fn status(&mut self, ui: &mut egui::Ui, window: &mut Window, path: &str) -> Option<Effect> {
        let repo = self.found_in(&Git::place(window)?)?;
        let state = repo.state.as_deref()?;
        let switching = self.switching_to(ui.ctx(), &repo.top);
        let branch = ui::status::git::Branch {
            switching,
            name: &state.status.head,
            behind: state.status.behind,
            ahead: state.status.ahead,
            operation: state.operation.as_deref(),
        };
        if ui::status::git::branch(ui, &branch).clicked() {
            return Some(Effect::Command(Command::SwitchBranch));
        }
        // While the diff has the keys, the line is about the file that the diff follows.
        if path == page::DIFF {
            let state = self.file_state(page::led_file(&window.tabs)?.path())?;
            ui::status::git::file(ui, state);
            return None;
        }
        let clicked = ui::status::git::file(ui, self.file_state(path)?).clicked();
        clicked.then_some(Effect::Command(Command::OpenDiff))
    }
}

/// The prompt that asks before the changes of a file since the index are discarded.
#[derive(PartialEq)]
pub(crate) struct Discarding;

/// The prompt that confirms stopping a branch switch.
#[derive(PartialEq)]
struct Stopping;

impl Root {
    /// Whether the file shown is in a repository that git has found.
    pub(crate) fn in_repository(&self) -> bool {
        self.window.tabs.active_path().is_some_and(|path| self.extensions.git.tracks(path))
    }

    /// Whether the repository of [`Git::place`] is one that git has found.
    pub(crate) fn has_branch(&self) -> bool {
        Git::place(&self.window).is_some_and(|folder| self.extensions.git.tracks_folder(&folder))
    }

    /// Whether the file shown differs from the last commit.
    pub(crate) fn has_changes(&self) -> bool {
        let path = self.window.tabs.active_path();
        path.is_some_and(|path| !self.extensions.git.changes(path).is_empty())
    }

    /// Whether the diff of the file shown has something to show.
    pub(crate) fn has_diff(&self) -> bool {
        let path = self.window.tabs.active_path();
        self.has_changes() || path.is_some_and(|p| self.extensions.git.file_state(p).is_some())
    }

    /// Whether the file shown differs from its index.
    pub(crate) fn has_unstaged(&self) -> bool {
        let path = self.window.tabs.active_path();
        let changes = path.map_or(&[][..], |path| self.extensions.git.changes(path));
        changes.iter().any(|change| !change.staged)
    }

    /// Moves the caret of the file shown to the next change.
    pub(crate) fn step_change(&mut self, forth: bool) {
        let Some(view) = self.window.tabs.active() else { return };
        let Some(path) = self.window.tabs.path(view).cloned() else { return };
        let changes = self.extensions.git.changes(&path);
        let starts: Vec<usize> = changes.iter().map(|change| change.lines.start).collect();
        let Some(text) = self.window.tabs.text_mut(view) else { return };
        let line =
            text.doc.text().char_to_line(text.selection().1.min(text.doc.text().len_chars()));
        let next = match forth {
            true => starts.iter().find(|&&start| start > line).or(starts.first()),
            false => starts.iter().rev().find(|&&start| start < line).or(starts.last()),
        };
        if let Some(&start) = next {
            self.reveal((path, (start, 0)..(start, 0)), false);
        }
    }

    /// Asks whether to discard the changes of the shown file since the index.
    pub(crate) fn ask_discard(&mut self) {
        let Some(tab) = self.window.tabs.active_tab() else { return };
        let Some(id) = tab.doc_id() else { return };
        let path = tab.path().clone();
        let label = crate::workspace::folders::label(&self.window.folders, &path);
        let detail = "The text goes back to what git's index has. Undo brings the changes back.";
        let choices = Choices::Confirm("Discard".into());
        let confirmation = Confirmation::new(Discarding, "Discard changes?", detail, choices);
        let subject = Subject { key: SubjectKey::Doc(id), ..Subject::new(path.to_string(), label) };
        self.window.modal.confirm(confirmation.about([subject]));
    }

    /// Opens the branch picker for the repository of [`Git::place`], or offers to stop a running switch.
    pub(crate) fn pick_branch(&mut self, ctx: &egui::Context) {
        if let Some(Switch { name, .. }) = &self.extensions.git.switching {
            let title = format!("Stop switching to `{name}`?");
            let detail = "Some files may already be from the new branch";
            let choices = Choices::Confirm("Stop".into());
            return self.window.modal.confirm(Confirmation::new(Stopping, title, detail, choices));
        }
        let Some(folder) = Git::place(&self.window) else { return };
        self.extensions.git.list_branches(ctx, &folder);
        self.extensions.palette.start("", Some(crate::features::palette::Picker::Branch));
    }
}

#[cfg(test)]
mod diff_tests;
#[cfg(test)]
mod tests;
