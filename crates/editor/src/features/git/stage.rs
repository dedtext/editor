//! Stages and unstages changes.
//!
//! Git writes the index, off the frame and one change at a time. The marks, the boxes and the counts follow once git
//! has given its state again.

use std::collections::VecDeque;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::changed::{Changed, Tracking};
use super::compare::{Chunk, Comparison};
use super::read::{self, Body, Version};
use super::{Git, git, run};
use crate::filetype::Kind;
use crate::system::work::{self, Job, Stdin, Work};
use crate::window::Window;

/// A change to the index of the repository at `top`.
pub(super) struct Staging {
    top: PathBuf,
    kind: Change,
}

enum Change {
    /// Stages every change of the files, or unstages them.
    Files {
        /// The paths from the top.
        paths: Vec<String>,
        /// The unsaved text of each open file to stage in place of the file on disk.
        texts: Vec<(String, Vec<u8>)>,
        stages: bool,
    },
    Chunk {
        relative: String,
        compared: Arc<Comparison>,
        chunk: Chunk,
        max_size: usize,
    },
}

/// The changes to the index that wait, and the one that runs.
#[derive(Default)]
pub(super) struct Stagings {
    waiting: VecDeque<Staging>,
    running: Option<(PathBuf, Option<Work<()>>)>,
}

impl Git {
    /// Stages every change of `files`, or unstages them where `stages` is false.
    pub(super) fn stage_files(&mut self, window: &Window, files: &[&Changed], stages: bool) {
        let Some(repo) = files.first().and_then(|file| self.known_repo(&file.path)) else {
            return;
        };
        let (mut paths, mut texts) = (Vec::new(), Vec::new());
        for file in files {
            let Some(relative) = repo.relative(&file.path) else { continue };
            let doc = window.tabs.doc(&file.path).filter(|doc| doc.dirty());
            match doc.filter(|doc| stages && Kind::codec(doc.path()).is_none()) {
                Some(doc) => texts.push((relative, doc.bytes())),
                None => {
                    // A renamed file leaves the index under both of its paths.
                    let entry = repo.state.as_ref().and_then(|state| state.entry(&relative));
                    paths.extend(entry.and_then(|entry| entry.from.clone()).filter(|_| !stages));
                    paths.push(relative);
                }
            }
        }
        let top = repo.top.clone();
        self.stagings
            .waiting
            .push_back(Staging { top, kind: Change::Files { paths, texts, stages } });
        window.ctx.request_repaint();
    }

    /// Stages the change `chunk` of `file` or unstages a staged one.
    pub(super) fn stage_chunk(&mut self, window: &Window, file: &Changed, chunk: u32) {
        let Body::Lines(compared) = &file.body else { return };
        let Some(chunk) = compared.chunks.get(chunk as usize).cloned() else { return };
        // A change of a whole file adds the file to the index or takes it out, which a text alone cannot.
        let new = compared.head.len() == 0 && (chunk.staged || compared.index.len() == 0);
        let deletes = match chunk.staged {
            true => compared.index.len() == 0,
            false => compared.text.len() == 0,
        };
        if file.untracked() || (compared.chunks.len() == 1 && (new || deletes)) {
            return self.stage_files(window, &[file], !chunk.staged);
        }
        let Some(repo) = self.known_repo(&file.path) else { return };
        let Some(relative) = repo.relative(&file.path) else { return };
        let (top, max_size) = (repo.top.clone(), self.limits.diff_size);
        let kind = Change::Chunk { relative, compared: Arc::clone(compared), chunk, max_size };
        self.stagings.waiting.push_back(Staging { top, kind });
        window.ctx.request_repaint();
    }

    /// Starts the next change to the index once the one before has ended, and asks git for its state again.
    pub(super) fn take_staged(&mut self, window: &mut Window) {
        if let Some((top, work)) = &mut self.stagings.running {
            let (_, Some(outcome)) = work::poll(work) else { return };
            if let work::Outcome::Failed(why) = outcome {
                window.shared.toasts.push(Err(why));
            }
            if let Some(repo) = self.repos.get_mut(top) {
                // A state that git began to read before the change may still have the old index.
                (repo.state_query, repo.stale) = (None, true);
            }
            self.stagings.running = None;
        }
        if let Some(staging) = self.stagings.waiting.pop_front() {
            let top = staging.top.clone();
            let work = Work::start(&window.ctx, Some(self.limits.background), move |job| {
                staging.kind.write(job, &staging.top)
            });
            self.stagings.running = Some((top, Some(work)));
        }
    }

    /// Whether `file` has changes that can be staged one by one.
    pub(super) fn stages_chunks(file: &Changed) -> bool {
        file.tracking != Tracking::Conflict
    }
}

impl Change {
    fn write(&self, job: &Job<()>, top: &Path) -> Result<(), String> {
        match self {
            Change::Files { paths, texts, stages } => {
                let command: &[&str] = if *stages { &["add", "-A"] } else { &["reset", "-q"] };
                if !paths.is_empty() {
                    let from = ["--pathspec-from-file=-", "--pathspec-file-nul"];
                    let args = [&["--literal-pathspecs"], command, &from].concat();
                    let input = paths.join("\0").into_bytes();
                    let failure = if *stages { "Could not stage" } else { "Could not unstage" };
                    write(job, top, &args, input).map_err(|why| format!("{failure}\n{why}"))?;
                }
                for (relative, bytes) in texts {
                    let path = format!("--path={relative}");
                    let args = ["hash-object", "-w", "--stdin", &path];
                    stage(job, top, relative, (&args, bytes.clone()))?;
                }
                Ok(())
            }
            Change::Chunk { relative, compared, chunk, max_size } => {
                let failure = |why: &str| {
                    let verb = if chunk.staged { "unstage" } else { "stage" };
                    format!("Could not {verb} the change in `{relative}`\n{why}")
                };
                let (index, hunk) = (&compared.index, &chunk.hunk);
                let from = if chunk.staged { &compared.head } else { &compared.text };
                if index.lossy || from.lossy {
                    return Err(failure("The file is not in UTF-8"));
                }
                // The lines were found in the index as it was read, and another program may have written it since.
                let now = read::texts(job, top, (relative, None), *max_size)?.index;
                if now != Version::Text(Arc::clone(index)) {
                    return Err(failure("The index changed"));
                }
                let written = match chunk.staged {
                    true => index.spliced(hunk.new.clone(), from, hunk.old.clone()),
                    false => index.spliced(hunk.old.clone(), from, hunk.new.clone()),
                };
                let args = ["hash-object", "-w", "--stdin"];
                stage(job, top, relative, (&args, written.into_bytes()))
                    .map_err(|why| failure(&why))
            }
        }
    }
}

/// Writes an object by `hash` and puts it into the index under the file's mode.
fn stage(
    job: &Job<()>,
    top: &Path,
    relative: &str,
    (hash, bytes): (&[&str], Vec<u8>),
) -> Result<(), String> {
    let object = write(job, top, hash, bytes)?;
    let entry = run(job, top, &["--literal-pathspecs", "ls-files", "-s", "--", relative])?;
    let mode = entry.split(' ').next().filter(|mode| !mode.is_empty());
    let mode = mode.unwrap_or(match executable(&top.join(relative)) {
        true => "100755",
        false => "100644",
    });
    let entry = format!("{mode},{},{relative}", object.trim());
    run(job, top, &["update-index", "--add", "--cacheinfo", &entry]).map(|_| ())
}

#[cfg(unix)]
fn executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    path.metadata().is_ok_and(|file| file.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn executable(_: &Path) -> bool {
    false
}

/// Runs `git` with `args` in `top` on the bytes `input`, and returns what git printed.
fn write(job: &Job<()>, top: &Path, args: &[&str], input: Vec<u8>) -> Result<String, String> {
    let mut process = job.spawn(git(top, args), Stdin::Bytes(input))?;
    let mut printed = String::new();
    process.stdout()?.read_to_string(&mut printed).map_err(|e| e.to_string())?;
    process.wait()?;
    Ok(printed)
}
