//! Backups of dirty/unsaved files.
//!
//! An unsaved file's text is written off the frame after typing has paused for [`BACKUP`] seconds on egui's clock.
//! A copy is saved in the backups folder using a hash of its workspace and path as a filename.
//!
//! A backup is removed when:
//!
//!   - Its tab closes.
//!   - The file becomes clean due to a save, a reload or undo.
//!   - The editor quits after a confirmation prompt.
//!
//! A backup is restored in the editor when the folder is re-opened as a workspace.
//!
//! - An untitled tab is backed up under the first open folder in the workspace, if any.
//! - Otherwise, an untitled tab is backed up under the window's own name, as a file outside every folder is.
//!
//! A running window locks a file named for the window, and the system unlocks the file when the window ends, even by
//! a crash. A window of no folder takes the lock of each window that has ended, and restores the
//! backups under that window's name. A window that still runs keeps its backups, so two windows never share one.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde_json::{Value, json};

use crate::document::Doc;
use crate::document::doc::Stamp;
use crate::system::storage::hash;
use crate::system::work::{self, Outcome, Work};
use crate::workspace::FilePath;
use crate::workspace::paths::untitled;

/// The seconds of pause in the edits of a dirty file after which its backup is written.
const BACKUP: f64 = 2.0;

/// Returns the folder where every opened folder keeps its backups.
pub fn folder() -> PathBuf {
    crate::system::storage::data().join("backup")
}

/// Returns the prefix that starts each backup name for a file in `folder`.
///
/// The empty folder names the backups of no folder that a build without window names wrote, which a window of no
/// folder still restores.
fn prefix(folder: &Path) -> String {
    format!("{:016x}-", hash(folder.as_os_str().as_encoded_bytes()))
}

/// Opens and locks the lock file at `path` unless another process has locked it.
fn lock(path: &Path) -> Option<File> {
    let file = File::options().create(true).truncate(false).write(true).open(path).ok()?;
    file.try_lock().is_ok().then_some(file)
}

/// The file that a window locks while it runs.
fn lock_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{}.lock", name.trim_end_matches('-')))
}

/// A file restored from its backup.
///
/// The tuple has the path, then a doc with the backed-up text as unsaved changes or the error of reading the backup.
/// Last is whether the file changed on disk since the backup was written.
pub type RestoredFile = (FilePath, Result<Doc, String>, bool);

/// The files read from backups.
type Reads = Vec<(String, RestoredFile)>;

#[derive(Default)]
pub struct Backups {
    /// The folder of the backups.
    dir: PathBuf,
    /// The folders of the workspace.
    folders: Vec<PathBuf>,
    /// The open files and the files whose backups are on disk.
    files: HashMap<FilePath, Backup>,
    /// The jobs reading the backups of each folder as it opens.
    restoring: Vec<(PathBuf, Work<Reads>)>,
    /// The start of the names of the backups of no folder that this window writes.
    window_prefix: Option<String>,
    /// The locks that this window took on backups of no folder that it writes or restored.
    locks: Vec<(String, File)>,
    /// The backups read to restore, by path, until [`Backups::keep`] or [`Backups::discard`] says what became of them.
    found: HashMap<FilePath, Backup>,
}

#[derive(Default)]
struct Backup {
    /// The folder that the backup was written for.
    folder: PathBuf,
    /// The start of the backup's name.
    name: String,
    /// The version of the text last seen and when on egui's clock it was first seen.
    seen: Option<(i32, f64)>,
    /// The version whose backup is on disk or being written.
    written: Option<i32>,
    /// The write or removal in flight.
    job: Option<Work<()>>,
}

impl Backups {
    /// Makes empty backups in `dir` for a workspace without a folder yet.
    pub fn new(dir: PathBuf) -> Backups {
        Backups { dir, ..Backups::default() }
    }

    /// Backs up the files of `folder` and starts to restore its backups.
    ///
    /// The empty folder stands for a window of no folder, and restores the backups of no folder of each ended window.
    pub fn restore(&mut self, ctx: &egui::Context, folder: &Path) {
        let names = match folder.as_os_str().is_empty() {
            true => self.claim(),
            false => {
                self.folders.push(folder.to_path_buf());
                vec![prefix(folder)]
            }
        };
        let (from, to) = (self.dir.clone(), folder.to_path_buf());
        let restoring = Work::start(ctx, None, move |job| {
            let mut taken = HashSet::new();
            let mut restored = Vec::new();
            for name in names {
                let read = restore(&from, &to, &name, &mut taken)?;
                restored.extend(read.into_iter().map(|file| (name.clone(), file)));
            }
            restored.sort_by(|a, b| a.1.0.cmp(&b.1.0));
            job.send(restored);
            Ok(())
        });
        self.restoring.push((folder.to_path_buf(), restoring));
    }

    /// Claims the locks of ended windows that left backups outside any folder.
    ///
    /// A lock that guards no backup is removed instead. The backups that were named by the empty folder are taken
    /// as if a window had left them.
    fn claim(&mut self) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else { return Vec::new() };
        let names: Vec<String> =
            entries.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        let backed_up =
            |name: &str| names.iter().any(|n| n.starts_with(name) && n.ends_with(".json"));
        let empty = prefix(Path::new(""));
        let locked =
            names.iter().filter_map(|n| n.strip_suffix(".lock")).map(|id| format!("{id}-"));
        let mut candidates: Vec<String> = locked.collect();
        if backed_up(&empty) && !candidates.contains(&empty) {
            candidates.push(empty);
        }
        let mut claimed = Vec::new();
        for name in candidates {
            if self.locks.iter().any(|(lock, _)| *lock == name) {
                continue;
            }
            let path = lock_path(&self.dir, &name);
            let Some(file) = lock(&path) else { continue };
            if backed_up(&name) {
                self.locks.push((name.clone(), file));
                claimed.push(name);
            } else {
                let _ = std::fs::remove_file(&path);
            }
        }
        claimed
    }

    /// Names this window's backups outside any folder by a prefix.
    ///
    /// The first call takes the lock. A window that cannot take its lock still writes its backups, and a window of no
    /// folder that starts later restores them as if this window had ended.
    fn window_prefix(&mut self) -> String {
        if let Some(prefix) = &self.window_prefix {
            return prefix.clone();
        }
        let random = std::hash::BuildHasher::hash_one(&std::hash::RandomState::new(), ());
        let prefix = format!("{random:016x}-");
        let path = lock_path(&self.dir, &prefix);
        if let Some(file) = std::fs::create_dir_all(&self.dir).ok().and_then(|()| lock(&path)) {
            self.locks.push((prefix.clone(), file));
        }
        self.window_prefix = Some(prefix.clone());
        prefix
    }

    /// Lets go of the locks, so that the window that a restart starts restores this window's backups of no folder.
    pub fn release(&mut self) {
        self.locks.iter().for_each(|(_, file)| drop(file.unlock()));
    }

    /// Reclaims the locks that [`Backups::release`] let go of.
    pub fn reclaim(&mut self) {
        self.locks.retain(|(_, file)| file.try_lock().is_ok());
    }

    /// Fetches or adds `path`'s backup, named by its folder, or by the window when `path` has no folder.
    fn backup(&mut self, path: &FilePath) -> &mut Backup {
        let missing = (!self.files.contains_key(path)).then(|| {
            let folder = self.folder_of(path);
            let name = match folder.as_os_str().is_empty() {
                true => self.window_prefix(),
                false => prefix(&folder),
            };
            Backup { folder, name, ..Backup::default() }
        });
        self.files.entry(path.clone()).or_insert_with(|| missing.unwrap_or_default())
    }

    /// Backs up the files of `folder` under no folder from now on.
    pub fn forget(&mut self, folder: &Path) {
        self.folders.retain(|f| f != folder);
    }

    /// Moves the backups of the folders under `from` to the same folders in `to`.
    ///
    /// A backup of an untitled tab is written again under its new name. The backup of a file follows the file's tab.
    pub fn follow(&mut self, from: &str, to: &str) {
        let moved = |folder: &Path| FilePath::from(folder).relocated(from, to).map(PathBuf::from);
        for folder in &mut self.folders {
            if let Some(moved) = moved(folder) {
                *folder = moved;
            }
        }
        for (path, backup) in self.files.iter_mut().filter(|(path, _)| untitled(path).is_some()) {
            let Some(folder) = moved(&backup.folder) else { continue };
            // Dropping the write in flight stops it.
            backup.job = None;
            _ = std::fs::remove_file(self.dir.join(file_name(&backup.name, path)));
            (backup.name, backup.folder, backup.written) = (prefix(&folder), folder, None);
        }
    }

    /// The folder that names the backup of `path`.
    fn folder_of(&self, path: &str) -> PathBuf {
        let untitled = untitled(path).is_some();
        let inside = self.folders.iter().filter(|folder| Path::new(path).starts_with(folder));
        let first = self.folders.first().filter(|_| untitled);
        let folder = inside.max_by_key(|folder| folder.as_os_str().len()).or(first);
        folder.cloned().unwrap_or_default()
    }

    /// The files read from the backups of a folder.
    pub fn restored(&mut self) -> Option<Result<Vec<RestoredFile>, String>> {
        // A job sends once and then ends, or fails without sending.
        let (at, restored) =
            self.restoring.iter_mut().enumerate().find_map(|(at, (_, work))| {
                let restored = match (work.take().pop(), work.outcome()) {
                    (Some(restored), _) => Ok(restored),
                    (None, None) => return None,
                    (None, Some(outcome)) => Err(outcome.why()),
                };
                Some((at, restored))
            })?;
        let (folder, _) = self.restoring.remove(at);
        let restored = restored.map(|restored| {
            let mut files = Vec::new();
            for (name, file) in restored {
                if let Ok(doc) = &file.1 {
                    let (folder, written) = (folder.clone(), Some(doc.version()));
                    let backup = Backup { folder, name, written, ..Backup::default() };
                    self.found.insert(file.0.clone(), backup);
                }
                files.push(file);
            }
            files
        });
        Some(restored)
    }

    /// Moves the backup of the restored file `from` to `to`'s name and removes `to`'s older one.
    pub fn keep(&mut self, from: &str, to: &FilePath) {
        let Some(mut backup) = self.found.remove(from) else { return };
        if let Some(old) = self.files.get(to)
            && old.written.is_some()
            && old.name != backup.name
        {
            let _ = std::fs::remove_file(self.dir.join(file_name(&old.name, to)));
        }
        if from != to {
            let file = self.dir.join(file_name(&backup.name, from));
            // A backup that cannot move is written again under its new name, once the frame sees it unwritten.
            if renamed(&self.dir, &backup.name, &file, to).is_err() {
                backup.written = None;
            }
        }
        self.files.insert(to.clone(), backup);
    }

    /// Removes the backup of the restored file `path`.
    pub fn discard(&mut self, path: &str) {
        if let Some(backup) = self.found.remove(path) {
            let _ = std::fs::remove_file(self.dir.join(file_name(&backup.name, path)));
        }
    }

    /// Writes the backups of paused dirty docs, removes those of clean ones and reports failures.
    pub fn pump<'d>(
        &mut self,
        ctx: &egui::Context,
        docs: impl Iterator<Item = &'d Doc>,
    ) -> Vec<String> {
        let now = ctx.input(|i| i.time);
        let mut failed = Vec::new();
        for (path, backup) in &mut self.files {
            let (_, outcome) = work::poll(&mut backup.job);
            if let Some(outcome) = outcome.filter(|outcome| *outcome != Outcome::Done) {
                failed.push(format!("Could not back up\n`{path}`: {}", outcome.why()));
            }
        }
        let mut open = HashSet::new();
        for doc in docs {
            open.insert(doc.path());
            if !self.files.contains_key(doc.path()) {
                self.backup(doc.path());
            }
            let Some(backup) = self.files.get_mut(doc.path()) else { continue };
            let dir = &self.dir;
            if backup.seen.is_none_or(|(version, _)| version != doc.version()) {
                backup.seen = Some((doc.version(), now));
            }
            let file = || dir.join(file_name(&backup.name, doc.path()));
            if backup.job.is_some() {
                continue;
            } else if !doc.dirty() {
                if backup.written.take().is_some() {
                    backup.job = Some(remove(ctx, file()));
                }
                continue;
            } else if backup.written == Some(doc.version()) {
                continue;
            }
            let since = backup.seen.map_or(now, |(_, since)| since);
            let wait = since + BACKUP - now;
            if wait > 0.0 {
                ctx.request_repaint_after(Duration::from_secs_f64(wait));
                continue;
            }
            let (dir, file, folder) = (dir.clone(), file(), backup.folder.clone());
            let (path, text, stamp) = (doc.path().clone(), doc.text().clone(), doc.stamp());
            backup.written = Some(doc.version());
            backup.job = Some(Work::start(ctx, None, move |job| {
                write(&dir, &file, &folder, &path, &text, stamp, || job.cancelled())
            }));
        }
        for (path, backup) in &mut self.files {
            if !open.contains(path) && backup.job.is_none() && backup.written.take().is_some() {
                let file = self.dir.join(file_name(&backup.name, path));
                backup.job = Some(remove(ctx, file));
            }
        }
        self.files.retain(|path, b| open.contains(path) || b.job.is_some() || b.written.is_some());
        failed
    }

    /// Writes the backup of each dirty doc of `docs` after waiting up to `wait` for the writes and removals in flight.
    pub fn flush<'d>(
        &mut self,
        docs: impl Iterator<Item = &'d Doc>,
        wait: Duration,
    ) -> Result<(), String> {
        let until = std::time::Instant::now() + wait;
        for backup in self.files.values_mut() {
            let Some(mut work) = backup.job.take() else { continue };
            while work.outcome().is_none() && std::time::Instant::now() < until {
                work.take();
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        for doc in docs.filter(|doc| doc.dirty()) {
            let dir = self.dir.clone();
            let backup = self.backup(doc.path());
            let file = dir.join(file_name(&backup.name, doc.path()));
            write(&dir, &file, &backup.folder, doc.path(), doc.text(), doc.stamp(), || false)
                .map_err(|why| format!("Could not back up `{}`: {why}", doc.path()))?;
            backup.written = Some(doc.version());
        }
        Ok(())
    }

    /// Removes every backup of the files of the folder.
    ///
    /// It removes each lock that is left guarding no backup, such as one whose backup could not be read.
    pub fn quit(&mut self) {
        for (path, backup) in std::mem::take(&mut self.files) {
            if backup.job.is_some() || backup.written.is_some() {
                drop(backup.job);
                let _ = std::fs::remove_file(self.dir.join(file_name(&backup.name, &path)));
            }
        }
        let names: Vec<String> = std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        for (name, _) in std::mem::take(&mut self.locks) {
            if !names.iter().any(|n| n.starts_with(&name) && n.ends_with(".json")) {
                let _ = std::fs::remove_file(lock_path(&self.dir, &name));
            }
        }
    }
}

/// Appends a hash of `path` to `name` to name the backup of `path`.
fn file_name(name: &str, path: &str) -> String {
    format!("{name}{:016x}.json", hash(path.as_bytes()))
}

/// Writes the backup `file` in `dir` of the text of `path` of `folder` unless the write is `cancelled` first.
fn write(
    dir: &Path,
    file: &Path,
    folder: &Path,
    path: &str,
    text: &ropey::Rope,
    stamp: Stamp,
    cancelled: impl Fn() -> bool,
) -> Result<(), String> {
    let fields = json!({
        "folder": FilePath::from(folder),
        "path": path,
        "stamp": stamp.map(|(time, size)| {
            let since = time.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
            [since.as_secs(), u64::from(since.subsec_nanos()), size]
        }),
    });
    let temp = file.with_extension("tmp");
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    // The text is written a chunk of the rope at a time, so that a large file's text is not held twice. The fields
    // end with it in one object, whose last brace is moved after it.
    let out = std::fs::File::create(&temp).map_err(|e| e.to_string())?;
    let mut out = std::io::BufWriter::new(out);
    let head = fields.to_string();
    let written = (|| {
        out.write_all(&head.as_bytes()[..head.len() - 1])?;
        out.write_all(b",\"text\":\"")?;
        for chunk in text.chunks() {
            if cancelled() {
                break;
            }
            let quoted = serde_json::to_string(chunk)?;
            out.write_all(&quoted.as_bytes()[1..quoted.len() - 1])?;
        }
        out.write_all(b"\"}")?;
        out.flush()
    })();
    written.map_err(|e| e.to_string())?;
    // A quit that cancelled this removes the backup, which a rename after it would bring back.
    if cancelled() {
        return std::fs::remove_file(&temp).map_err(|e| e.to_string());
    }
    std::fs::rename(&temp, file).map_err(|e| e.to_string())
}

/// Removes the backup `file` off the frame.
fn remove(ctx: &egui::Context, file: PathBuf) -> Work<()> {
    Work::start(ctx, None, move |_| match std::fs::remove_file(&file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    })
}

/// Restores the files of `folder` from its backups in `dir` that start with `name`.
///
/// Each is a doc of the file on disk, or a new file where the file is gone. Its text is the backed-up text, one step
/// of its history away from the text on disk.
///
/// A backup whose text is the file's on disk is removed, and one that cannot be read is named by its own file. A backup
/// that names its file by its path inside the folder is restored by the file's absolute path.
///
/// An untitled file whose path is in `taken` takes the next untitled path. Each restored untitled path joins `taken`.
fn restore(
    dir: &Path,
    folder: &Path,
    name: &str,
    taken: &mut HashSet<String>,
) -> Result<Vec<RestoredFile>, String> {
    let entries = match std::fs::read_dir(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries.map_err(|e| e.to_string())?,
    };
    let mut restored = Vec::new();
    for entry in entries {
        let file = entry.map_err(|e| e.to_string())?.path();
        let base = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if !base.starts_with(name) || !base.ends_with(".json") {
            continue;
        }
        let read = std::fs::read_to_string(&file).map_err(|e| e.to_string());
        let backup =
            read.and_then(|r| serde_json::from_str::<Value>(&r).map_err(|e| e.to_string()));
        let fields = backup.as_ref().ok().and_then(|backup| {
            let field = |key| backup.get(key).and_then(Value::as_str);
            Some((field("folder")?, field("path")?, field("text")?, stamp(&backup["stamp"])))
        });
        let Some((backed_up, path, text, stamp)) = fields else {
            let why = backup.err().unwrap_or_else(|| "it is not a backup".into());
            restored.push((
                FilePath::from(&base),
                Err(format!("Could not read its backup: {why}")),
                false,
            ));
            continue;
        };
        // Another folder whose name hashes alike.
        if Path::new(backed_up) != folder {
            continue;
        }
        let untitled = untitled(path).is_some();
        let (path, file) = match untitled || Path::new(path).is_absolute() {
            true if untitled && taken.contains(path) => {
                let free =
                    (1..).map(crate::workspace::untitled_nth).find(|p| !taken.contains(p.as_str()));
                renamed(dir, name, &file, &free.unwrap_or_default())?
            }
            true => (path.to_string(), file),
            false => renamed(dir, name, &file, &FilePath::from(folder.join(path)))?,
        };
        if untitled {
            taken.insert(path.clone());
        }
        let doc = Doc::with_text(folder, &path, text).map(|doc| {
            let changed = doc.stamp() != stamp;
            (doc, changed)
        });
        match doc {
            Ok((doc, _)) if !doc.dirty() => {
                std::fs::remove_file(&file).map_err(|e| e.to_string())?
            }
            Ok((doc, changed)) => restored.push((FilePath::from(&path), Ok(doc), changed)),
            Err(why) => restored.push((FilePath::from(&path), Err(why), false)),
        }
    }
    Ok(restored)
}

/// Moves the backup `file` to the file `path`.
fn renamed(dir: &Path, name: &str, file: &Path, path: &str) -> Result<(String, PathBuf), String> {
    let text = std::fs::read_to_string(file).map_err(|e| e.to_string())?;
    let mut backup: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let fields = backup.as_object_mut().ok_or("it is not a backup")?;
    fields.insert("path".to_string(), Value::from(path));
    let to = dir.join(file_name(name, path));
    std::fs::write(&to, backup.to_string()).map_err(|e| e.to_string())?;
    std::fs::remove_file(file).map_err(|e| e.to_string())?;
    Ok((path.to_string(), to))
}

/// The stamp that a backup stores, as `[seconds, nanoseconds, size]`.
fn stamp(value: &Value) -> Stamp {
    let [seconds, nanos, size] = [0, 1, 2].map(|at| value.get(at).and_then(Value::as_u64));
    let since = Duration::new(seconds?, u32::try_from(nanos?).ok()?);
    Some((SystemTime::UNIX_EPOCH + since, size?))
}

#[cfg(test)]
mod tests;
