//! Applying edits to several files at once.
//!
//! - Every open file is checked before any file is edited, so that a failure edits nothing.
//! - The edits of an open file are applied to its text as one step of its history, and left unsaved.
//! - The edits of a file that is not open are written to it off the frame, and then noted as written.
//! - A file whose edits say what they replace is left as it is where that text has moved.
//! - The whole change is one transaction of the workspace's history, whose id each open file's step shares.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use ropey::Rope;

use crate::document::doc::{self, Replacement};
use crate::document::workspace::{Change, WorkspaceHistory};
use crate::document::{TransactionId, file};
use crate::system::work::{Outcome, Work};
use crate::window::Tabs;
use crate::workspace::FilePath;
use crate::workspace::folders;

/// The edits of one file, and the version of its text that they edit where the file is open.
pub(crate) struct FileEdits {
    pub(crate) path: FilePath,
    /// The version that an open file must still be at.
    pub(crate) version: Option<i32>,
    pub(crate) edits: Vec<Replacement>,
    /// The text that each edit replaces.
    pub(crate) replaces: Option<Vec<String>>,
}

/// The user-facing messages of an application of edits.
pub(crate) struct Messages {
    /// The name of the action.
    pub(crate) name: &'static str,
    /// The words after the path of an open file that changed since its edits were computed.
    pub(crate) changed: &'static str,
    /// The words of the toast of a finished application before the count of files.
    pub(crate) done: &'static str,
    /// The words of the toast of a write that failed before why.
    pub(crate) unfinished: &'static str,
    /// The words of the toast before the paths of the files that it left as they were.
    pub(crate) left: &'static str,
}

/// The result of the write of a file that is not open.
enum Wrote {
    /// The file at the path was written.
    Written(FilePath, Arc<str>, Arc<str>),
    /// The file no longer has the text that its edits replace, so the file was left unchanged.
    Left(FilePath),
}

/// The files that are not open and that an application writes off the frame.
pub(crate) struct Applying {
    messages: Messages,
    work: Work<Wrote>,
    /// The id of the change, and the edits that take back what it changed so far.
    id: TransactionId,
    back: Vec<Change>,
    written: Vec<FilePath>,
    left: Vec<FilePath>,
}

impl WorkspaceHistory {
    /// Applies every edit of `files` or says why it applies none.
    ///
    /// It fails, before anything is edited, in these cases:
    ///
    /// - the files of an earlier application are still being written;
    /// - an open file is not at the version of its edits, nor has what they replace;
    /// - an open file is not shown as text;
    /// - two edits of an open file overlap.
    pub(crate) fn apply(
        &mut self,
        egui: &egui::Context,
        (tabs, folders): (&mut Tabs, &[PathBuf]),
        (files, utf16): (Vec<FileEdits>, bool),
        messages: Messages,
    ) -> Result<(), String> {
        if self.applying.is_some() {
            return Err("The files of the last change are still being written".into());
        }
        let (mut texts, mut closed) = (Vec::new(), Vec::new());
        for FileEdits { path, version, edits, replaces } in
            files.into_iter().filter(|f| !f.edits.is_empty())
        {
            if !tabs.contains(&path) {
                closed.push((path, edits, replaces));
                continue;
            }
            let label = folders::label(folders, &path);
            let Some(doc) = tabs.doc(&path) else {
                return Err(format!("`{label}` is open, but not as text"));
            };
            let intact = replaces.as_ref().is_some_and(|r| unchanged(doc.text(), &edits, r, utf16));
            if version != Some(doc.version()) && !intact {
                return Err(format!("`{label}` {}", messages.changed));
            }
            match doc::edited(doc.text(), &edits, utf16) {
                Some(text) => texts.push((path, text)),
                None => return Err(format!("Its edits of `{label}` overlap")),
            }
        }
        let id = self.next_id();
        let mut back = Vec::new();
        for (path, text) in texts {
            if let Some(mut doc) = tabs.text(&path) {
                let version = doc.version();
                doc.reformat(&text);
                if doc.version() != version {
                    doc.join(id);
                    back.push(Change::Step { path: path.clone(), redo: false });
                }
            }
            tabs.iter_mut().filter(|t| t.path() == path).for_each(|t| t.transient = false);
        }
        if closed.is_empty() {
            self.record_across(messages.name.into(), back, Some(id));
        } else {
            let work = write(egui, closed, utf16);
            let (written, left) = (Vec::new(), Vec::new());
            self.applying = Some(Applying { messages, work, id, back, written, left });
        }
        Ok(())
    }

    /// Collects the paths that an application wrote, and at the end notes them in `tabs` and reports the outcome.
    pub(crate) fn applies(
        &mut self,
        (tabs, folders): (&mut Tabs, &[PathBuf]),
        toasts: &mut ui::Toasts,
    ) {
        let Some(Applying { messages, mut work, id, mut back, mut written, mut left }) =
            self.applying.take()
        else {
            return;
        };
        for wrote in work.take() {
            match wrote {
                Wrote::Written(path, before, after) => {
                    back.push(Change::Write { path: path.clone(), from: after, to: before });
                    written.push(path);
                }
                Wrote::Left(path) => left.push(path),
            }
        }
        let why = match work.outcome() {
            None => {
                return self.applying = Some(Applying { messages, work, id, back, written, left });
            }
            Some(Outcome::Done) => None,
            Some(outcome) => Some(outcome.why()),
        };
        // A change that failed part of the way is recorded too.
        self.record_across(messages.name.into(), back, Some(id));
        let files = if written.len() == 1 { "file" } else { "files" };
        toasts.push(match why {
            None => Ok(format!("{} {} {files}", messages.done, written.len())),
            Some(why) => Err(format!("{}\n{why}", messages.unfinished)),
        });
        if !left.is_empty() {
            let label = |p: &FilePath| format!("`{}`", folders::label(folders, p));
            let paths: Vec<String> = left.iter().map(label).collect();
            toasts.push(Err(format!("{}\n{}", messages.left, paths.join(", "))));
        }
        tabs.documents.written.extend(written);
    }
}

/// A file that is not open.
type Closed = (FilePath, Vec<Replacement>, Option<Vec<String>>);

/// Writes the edits of each file of `closed` to it off the frame.
///
/// The files are written on a thread for each CPU but one. The first failure ends the job,
/// and the others stop at their next file.
fn write(ctx: &egui::Context, closed: Vec<Closed>, utf16: bool) -> Work<Wrote> {
    Work::start(ctx, None, move |job| {
        let (next, failure) = (AtomicUsize::new(0), OnceLock::new());
        let threads = crate::system::threads(closed.len());
        std::thread::scope(|scope| {
            for _ in 0..threads {
                scope.spawn(|| {
                    while !job.cancelled() && failure.get().is_none() {
                        let Some(file) = closed.get(next.fetch_add(1, Ordering::Relaxed)) else {
                            return;
                        };
                        match write_one(file, utf16) {
                            Ok(wrote) => _ = job.send(wrote),
                            Err(why) => _ = failure.set(why),
                        }
                    }
                });
            }
        });
        failure.into_inner().map_or(Ok(()), Err)
    })
}

/// Writes the edits of one file that is not open, or leaves the file unchanged where its text moved.
fn write_one((path, edits, replaces): &Closed, utf16: bool) -> Result<Wrote, String> {
    let before = file::read_text(path).map_err(|e| format!("`{path}`: {e}"))?;
    let text = Rope::from(before.as_str());
    if replaces.as_ref().is_some_and(|r| !unchanged(&text, edits, r, utf16)) {
        return Ok(Wrote::Left(path.clone()));
    }
    let after =
        doc::edited(&text, edits, utf16).ok_or_else(|| format!("Its edits of `{path}` overlap"))?;
    file::write_text(path, &after)?;
    Ok(Wrote::Written(path.clone(), before.into(), after.into()))
}

/// Whether `text` still has each of `replaces` where its edit of `edits` starts and ends.
fn unchanged(text: &Rope, edits: &[Replacement], replaces: &[String], utf16: bool) -> bool {
    edits.len() == replaces.len()
        && edits.iter().zip(replaces).all(|((start, end, _), old)| {
            let (start, end) = (doc::char_at(text, *start, utf16), doc::char_at(text, *end, utf16));
            start <= end && text.slice(start..end) == old.as_str()
        })
}
