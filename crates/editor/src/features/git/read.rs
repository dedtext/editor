//! Reads the state of a repository from git, off the frame.
//!
//! One answer has the state of every changed file and the texts to compare. Each part of the window then shows the same
//! state in the same frame.

use std::collections::{BTreeSet, HashMap};
use std::io::{BufRead as _, BufReader, Read, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use super::compare::{Comparison, Source};
use super::parse::{self, Entry, Status};
use super::{conflicts, git, run};
use crate::system::work::{Job, Stdin};
use crate::workspace::FilePath;

/// The state of a repository that git gives.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct State {
    pub(crate) status: Status,
    pub(crate) operation: Option<String>,
    /// The address of the remote that [`parse::remote_name`] chooses for the branch.
    pub(crate) remote: Option<String>,
    /// The full path of each file in conflict and the lines where its conflicts start.
    pub(crate) conflicts: Vec<(FilePath, Vec<usize>)>,
    /// The paths from the top of the files that git neither tracks nor ignores.
    pub(crate) untracked: BTreeSet<String>,
    /// The texts of each open file in the last commit and in the index.
    pub(super) texts: HashMap<String, Texts>,
    /// Each changed file as compared on disk, while a diff is open.
    pub(super) files: HashMap<String, Arc<FileDiff>>,
    /// Whether `files` has every changed file.
    pub(super) compares: bool,
}

impl State {
    /// Finds the changed tracked file at `relative`.
    pub(crate) fn entry(&self, relative: &str) -> Option<&Entry> {
        self.status.entries.iter().find(|entry| entry.path == relative)
    }
}

/// The text of a file in the last commit or in the index.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum Version {
    #[default]
    Missing,
    /// The size is past the limit.
    Large,
    Binary,
    Text(Arc<Source>),
}

impl Version {
    /// Reads a text from `bytes` unless a NUL near their start marks them as binary.
    fn new(bytes: Vec<u8>) -> Version {
        match bytes.iter().take(8_000).any(|&byte| byte == 0) {
            true => Version::Binary,
            false => Version::Text(Arc::new(Source::from_bytes(bytes))),
        }
    }

    /// Reads the text or the reason that it cannot be compared. A missing file has an empty text.
    pub(super) fn text(&self) -> Result<Arc<Source>, &'static str> {
        match self {
            Version::Missing => Ok(Arc::default()),
            Version::Large => Err("The file is too large to compare"),
            Version::Binary => Err("Binary file"),
            Version::Text(text) => Ok(Arc::clone(text)),
        }
    }
}

/// The texts of a file in the last commit and in the index.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Texts {
    pub(super) head: Version,
    pub(super) index: Version,
}

/// The lines of a file that changed, or why they cannot be shown.
#[derive(Clone, Debug)]
pub(crate) enum Body {
    Lines(Arc<Comparison>),
    Note(&'static str),
}

/// The objects in git and the stamp on disk that a [`FileDiff`] reflects.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Origin {
    head: Option<String>,
    index: Option<String>,
    disk: Option<(Option<SystemTime>, u64)>,
}

/// A file on disk compared with the index and the last commit.
pub(super) struct FileDiff {
    origin: Origin,
    pub(super) body: Body,
}

impl FileDiff {
    /// Whether the file is not on disk.
    pub(super) fn gone(&self) -> bool {
        self.origin.disk.is_none()
    }
}

impl PartialEq for FileDiff {
    fn eq(&self, other: &FileDiff) -> bool {
        self.origin == other.origin
    }
}

/// The parts of a repository's state to read.
pub(super) struct Query {
    pub(super) top: PathBuf,
    pub(super) git_dir: PathBuf,
    /// The open files by their paths from the top.
    pub(super) docs: Vec<String>,
    /// Whether to compare every changed file, for a diff that is open.
    pub(super) compares: bool,
    /// The last state. Its comparisons are used again where nothing changed.
    pub(super) last: Option<Arc<State>>,
    /// The most bytes of a text that is compared, and of all texts that one answer reads.
    pub(super) max_size: usize,
    pub(super) budget: usize,
}

/// Reads the state for `query` and sends the last one again where nothing changed.
///
/// The first state of a repository is sent before its untracked files are found, so that the branch shows sooner.
pub(super) fn state(job: &Job<Arc<State>>, query: &Query) -> Result<(), String> {
    let top = &query.top;
    let args = ["status", "--porcelain=v2", "--branch", "-z", "--untracked-files=no"];
    let status = parse::status(&run(job, top, &args)?);
    // Git fails where no key matches, as in a repository without a remote.
    let config = run(job, top, &["config", "-z", "--get-regexp", parse::REMOTES]);
    let config = config.unwrap_or_default();
    let remote = parse::remote_name(&config, &status.head);
    let remote = remote.and_then(|name| run(job, top, &["remote", "get-url", name]).ok());
    let remote = remote.map(|url| url.trim().to_string()).filter(|url| !url.is_empty());
    let conflicts = (status.conflicted.iter())
        .map(|path| {
            let full = top.join(path);
            let text = std::fs::read_to_string(&full).unwrap_or_default();
            let starts = conflicts(&text).into_iter().map(|c| c.start).collect();
            (FilePath::from(full), starts)
        })
        .collect();
    let operation = parse::operation(&query.git_dir);
    let mut state = State { operation, status, remote, conflicts, ..State::default() };
    if query.last.is_none() {
        job.send(Arc::new(state.clone()));
    }
    state.untracked = untracked(job, top)?;
    // A path cut at a line break would name another file, so such a file is not read.
    let docs = query.docs.iter().filter(|path| !path.contains('\n'));
    let docs: Vec<(&String, [String; 2])> =
        docs.map(|path| (path, object_names(state.entry(path), path))).collect();
    let specs: Vec<&str> = docs.iter().flat_map(|(_, specs)| specs).map(String::as_str).collect();
    let mut found = objects(job, top, &specs, (query.max_size, usize::MAX))?.into_iter();
    for (path, _) in docs {
        let (head, index) = (found.next().unwrap_or_default(), found.next().unwrap_or_default());
        state.texts.insert(path.clone(), Texts { head, index });
    }
    if query.compares {
        (state.files, state.compares) = (files(job, query, &state)?, true);
    }
    let last = query.last.as_ref().filter(|last| ***last == state);
    job.send(last.cloned().unwrap_or_else(|| Arc::new(state)));
    Ok(())
}

/// Reads git's texts of the file at `relative` by its `entry` in the last state.
pub(super) fn texts<T>(
    job: &Job<T>,
    top: &Path,
    (relative, entry): (&str, Option<&Entry>),
    max_size: usize,
) -> Result<Texts, String> {
    let specs = object_names(entry, relative);
    let specs = specs.each_ref().map(String::as_str);
    let mut found = objects(job, top, &specs, (max_size, usize::MAX))?.into_iter();
    Ok(Texts { head: found.next().unwrap_or_default(), index: found.next().unwrap_or_default() })
}

/// Chooses object names for the last commit and the index and leaves a missing one empty.
///
/// A file without an entry is the same in both.
fn object_names(entry: Option<&Entry>, relative: &str) -> [String; 2] {
    match entry {
        Some(entry) => [&entry.head, &entry.index].map(|hash| hash.clone().unwrap_or_default()),
        None => [format!(":{relative}"), format!(":{relative}")],
    }
}

/// Lists the files that git neither tracks nor ignores, or none where the person's settings hide them.
fn untracked<T>(job: &Job<T>, top: &Path) -> Result<BTreeSet<String>, String> {
    let shows = run(job, top, &["config", "--get", "status.showUntrackedFiles"]);
    if shows.is_ok_and(|shows| matches!(shows.trim(), "no" | "false")) {
        return Ok(BTreeSet::new());
    }
    let printed = run(job, top, &["ls-files", "-z", "--others", "--exclude-standard"])?;
    // A path that ends in a slash is a repository inside this one.
    let paths = printed.split('\0').filter(|path| !path.is_empty() && !path.ends_with('/'));
    Ok(paths.map(str::to_owned).collect())
}

/// Reads the objects `specs` with one run of git up to `max_size` bytes each and `budget` in all.
fn objects<T>(
    job: &Job<T>,
    top: &Path,
    specs: &[&str],
    (max_size, mut budget): (usize, usize),
) -> Result<Vec<Version>, String> {
    // Git gives an object again for each time that it is asked for, so each is asked for once.
    let mut places: HashMap<&str, usize> = HashMap::new();
    let mut input = Vec::new();
    for spec in specs.iter().filter(|spec| !spec.is_empty()) {
        let next = places.len();
        places.entry(spec).or_insert_with(|| {
            input.extend_from_slice(spec.as_bytes());
            input.push(b'\n');
            next
        });
    }
    let mut versions = vec![Version::Missing; places.len()];
    if !versions.is_empty() {
        let mut process = job.spawn(git(top, &["cat-file", "--batch"]), Stdin::Bytes(input))?;
        let mut out = BufReader::new(process.stdout()?);
        for version in &mut versions {
            let mut header = Vec::new();
            out.read_until(b'\n', &mut header).map_err(|e| e.to_string())?;
            let header = String::from_utf8_lossy(&header);
            let mut fields = header.trim_end().rsplit(' ');
            let Some(size) = fields.next().and_then(|size| size.parse::<usize>().ok()) else {
                continue;
            };
            let is_blob = fields.next() == Some("blob");
            let mut content = out.by_ref().take(size as u64);
            if is_blob && size <= max_size.min(budget) {
                budget -= size;
                let mut bytes = Vec::with_capacity(size);
                content.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
                *version = Version::new(bytes);
            } else {
                std::io::copy(&mut content, &mut std::io::sink()).map_err(|e| e.to_string())?;
                *version = if is_blob { Version::Large } else { Version::Missing };
            }
            // A line end follows each object.
            out.read_exact(&mut [0]).map_err(|e| e.to_string())?;
        }
        drop(out);
        process.wait()?;
    }
    let place = |spec: &&str| places.get(spec).map_or(Version::Missing, |at| versions[*at].clone());
    Ok(specs.iter().map(place).collect())
}

/// Compares each changed file on disk, and takes the comparison of `query.last` where the file is as it was.
fn files<T>(
    job: &Job<T>,
    query: &Query,
    state: &State,
) -> Result<HashMap<String, Arc<FileDiff>>, String> {
    let last = query.last.as_ref().map(|last| &last.files);
    let tracked = state.status.entries.iter().map(|entry| {
        let origin = Origin { head: entry.head.clone(), index: entry.index.clone(), disk: None };
        (&entry.path, origin, entry.submodule)
    });
    let untracked = state.untracked.iter();
    // A file that left the index but not the disk has an entry already.
    let untracked = untracked.filter(|path| state.entry(path).is_none());
    let untracked = untracked.map(|path| (path, Origin::default(), false));
    let (mut found, mut due) = (HashMap::new(), Vec::new());
    for (path, mut origin, submodule) in tracked.chain(untracked) {
        if submodule {
            let diff = FileDiff { origin, body: Body::Note("Submodule") };
            found.insert(path.clone(), Arc::new(diff));
            continue;
        }
        let disk = std::fs::symlink_metadata(query.top.join(path)).ok();
        let disk = disk.filter(|disk| !disk.is_dir());
        origin.disk = disk.map(|disk| (disk.modified().ok(), disk.len()));
        match last.and_then(|last| last.get(path)).filter(|diff| diff.origin == origin) {
            Some(diff) => _ = found.insert(path.clone(), Arc::clone(diff)),
            None => due.push((path, origin)),
        }
    }
    let empty = |hash: &Option<String>| hash.clone().unwrap_or_default();
    let specs: Vec<String> =
        due.iter().flat_map(|(_, origin)| [empty(&origin.head), empty(&origin.index)]).collect();
    let specs: Vec<&str> = specs.iter().map(String::as_str).collect();
    let mut read = objects(job, &query.top, &specs, (query.max_size, query.budget))?.into_iter();
    let mut budget = query.budget;
    for (path, origin) in due {
        if job.cancelled() {
            break;
        }
        let (head, index) = (read.next().unwrap_or_default(), read.next().unwrap_or_default());
        let size = origin.disk.map_or(0, |(_, size)| size as usize);
        let text = match () {
            () if origin.disk.is_none() => Version::Missing,
            () if size > query.max_size.min(budget) => Version::Large,
            () => on_disk(&query.top.join(path)),
        };
        budget -= size.min(budget);
        let body = compared(&Texts { head, index }, &text);
        found.insert(path.clone(), Arc::new(FileDiff { origin, body }));
    }
    Ok(found)
}

/// Reads the file at `path` or the target of a link there.
fn on_disk(path: &Path) -> Version {
    let bytes = match std::fs::read_link(path) {
        Ok(target) => {
            let mut bytes = Vec::new();
            _ = write!(bytes, "{}", FilePath::from(target));
            Ok(bytes)
        }
        Err(_) => std::fs::read(path),
    };
    bytes.map_or(Version::Missing, Version::new)
}

/// Compares `text` with `texts`, or says why it cannot be compared.
fn compared(texts: &Texts, text: &Version) -> Body {
    let all = || Ok::<_, &'static str>((texts.head.text()?, texts.index.text()?, text.text()?));
    match all() {
        Err(why) => Body::Note(why),
        Ok((head, index, text)) => {
            let staged = head.hunks(&index);
            let comparison = Comparison::new(head, index, text, &staged);
            match comparison.chunks.is_empty() {
                true => Body::Note("No lines changed"),
                false => Body::Lines(Arc::new(comparison)),
            }
        }
    }
}
