//! The workspace's history of what belongs to no one document.
//!
//! It also keeps every change across files, whose transaction shares its id with a step of each open file's history.

use std::path::Path;
use std::sync::Arc;

use crate::document::history::{Edit, Transaction};
use crate::document::{History, TransactionId, file};
use crate::system::trash;
use crate::system::work;
use crate::window::Tabs;
use crate::workspace::FilePath;
use crate::workspace::paths;

pub(crate) use undo::PathMoves;

mod undo;

/// A change of the files of the workspace that reverses itself.
pub(crate) enum Change {
    /// A move of the file or folder at `from` to `to`, as a rename, a drag or the paste of a cut makes.
    Move { from: FilePath, to: FilePath },
    /// A move of the file or folder at `path` to the Trash.
    Trash { path: FilePath, confirm: bool },
    /// A move of the item at `from` in the Trash back to `to`.
    Restore { from: FilePath, to: FilePath, confirm: bool },
    /// The step of the history of the open file at `path` that an undo takes back, or a redo makes again where `redo`.
    Step { path: FilePath, redo: bool },
    /// A rewrite of the file at `path` from the text `from` to the text `to`.
    Write { path: FilePath, from: Arc<str>, to: Arc<str> },
}

/// The disk, which the workspace's edits act on.
pub(crate) struct Disk<'a> {
    /// The command that moves the paths after it to the Trash and prints where each went there.
    trash: Vec<String>,
    /// The open files and the histories of closed ones.
    tabs: Option<&'a mut Tabs>,
    /// The destination of each path that an edit moved, none for the Trash, for the tabs and the tree to follow.
    pub(crate) moved: Vec<(FilePath, Option<FilePath>)>,

    /// Why each edit that failed did.
    pub(crate) failures: Vec<String>,
}

impl<'a> Disk<'a> {
    pub(crate) fn new(trash: Vec<String>, tabs: Option<&'a mut Tabs>) -> Self {
        Disk { trash, tabs, moved: Vec::new(), failures: Vec::new() }
    }

    /// Renames `from` to `to`, noting why where the rename failed.
    fn rename(&mut self, from: &str, to: &str) -> bool {
        let renamed = std::fs::rename(from, to);
        match &renamed {
            Ok(()) => self.moved.push((from.into(), Some(to.into()))),
            Err(why) => self.failures.push(format!("`{}`: {why}", paths::name(from))),
        }
        renamed.is_ok()
    }
}

impl Edit<Disk<'_>> for Change {
    /// Applies the change to the disk, and notes in `disk` why where the change failed.
    fn apply(self, disk: &mut Disk) -> Result<Change, Change> {
        match self {
            Change::Move { from, to } => match disk.rename(&from, &to) {
                true => Ok(Change::Move { from: to, to: from }),
                false => Err(Change::Move { from, to }),
            },
            Change::Restore { from, to, confirm } => match disk.rename(&from, &to) {
                true => Ok(Change::Trash { path: to, confirm }),
                false => Err(Change::Restore { from, to, confirm }),
            },
            Change::Trash { path, confirm } => match trash::run(&disk.trash, &path) {
                Ok(from) => {
                    disk.moved.push((path.clone(), None));
                    Ok(Change::Restore { from: FilePath::from(from), to: path, confirm })
                }
                Err(why) => {
                    disk.failures.push(why);
                    Err(Change::Trash { path, confirm })
                }
            },
            Change::Step { path, redo } => {
                let stepped = match disk.tabs.as_mut() {
                    Some(tabs) if tabs.contains(&path) => {
                        if let Some(mut text) = tabs.text(&path) {
                            text.undo(redo);
                        }
                        Ok(())
                    }
                    Some(tabs) => match tabs.documents.closed.get_mut(&path) {
                        Some(closed) => (closed.step(&path, redo))
                            .map(|()| tabs.documents.written.push(path.clone())),
                        None => Err(format!("`{}` changed since", paths::name(&path))),
                    },
                    None => Err(format!("`{}` is not open", paths::name(&path))),
                };
                match stepped {
                    Ok(()) => Ok(Change::Step { path, redo: !redo }),
                    Err(why) => {
                        disk.failures.push(why);
                        Err(Change::Step { path, redo })
                    }
                }
            }
            Change::Write { path, from, to } => match file::write_text(&path, &to) {
                Ok(()) => {
                    // A file opened since, with no changes of its own, shows the text written at once.
                    if let Some(tabs) = disk.tabs.as_mut() {
                        if let Some(mut text) = tabs.text(&path) {
                            text.reload(to.to_string());
                        }
                        tabs.documents.written.push(path.clone());
                    }
                    Ok(Change::Write { path, from: to, to: from })
                }
                Err(why) => {
                    disk.failures.push(why);
                    Err(Change::Write { path, from, to })
                }
            },
        }
    }
}

impl Change {
    /// Why the change cannot apply to the files as they are now.
    ///
    /// A file's step must still be the step `id` of its history, and a file that was not open must still have its text.
    /// Where either has changed since, `label` names the file.
    pub(crate) fn refusal(
        &self,
        tabs: &Tabs,
        id: Option<TransactionId>,
        redo: bool,
        label: impl Fn(&str) -> String,
    ) -> Option<String> {
        let exists = |path: &str| Path::new(path).symlink_metadata().is_ok();
        let (name, changed) = (paths::name, |path| format!("`{}` changed since", label(path)));
        match self {
            Change::Step { path, .. } => {
                let next = match tabs.doc(path) {
                    Some(doc) => doc.next_id(redo),
                    None => (tabs.documents.closed.get(path))
                        .filter(|closed| closed.current(path))
                        .and_then(|closed| closed.next_id(redo)),
                };
                (next.is_none() || next != id).then(|| changed(path))
            }
            Change::Write { path, from, .. } => {
                let dirty = tabs.doc(path).is_some_and(|doc| doc.dirty());
                let text = file::read_text(path).ok();
                (dirty || text.as_deref() != Some(&**from)).then(|| changed(path))
            }
            Change::Move { from, .. } if !exists(from) => {
                Some(format!("`{}` no longer exists", name(from)))
            }
            Change::Restore { from, to, .. } if !exists(from) => {
                Some(format!("`{}` is no longer in the Trash", name(to)))
            }
            Change::Move { to, .. } | Change::Restore { to, .. } if exists(to) => {
                Some(format!("`{}` already exists", name(to)))
            }
            Change::Trash { path, .. } if !exists(path) => {
                Some(format!("`{}` no longer exists", name(path)))
            }
            _ => None,
        }
    }

    /// Whether the change acts only on files.
    pub(crate) fn files_only(&self) -> bool {
        matches!(self, Change::Move { .. } | Change::Trash { .. } | Change::Restore { .. })
    }

    /// The file that the change rewrites.
    pub(crate) fn rewritten(&self) -> Option<&str> {
        match self {
            Change::Step { path, .. } | Change::Write { path, .. } => Some(path),
            _ => None,
        }
    }
}

/// A history of the workspace.
#[derive(Default)]
pub(crate) struct WorkspaceHistory {
    pub(crate) history: History<Change, String>,
    /// The count of the ids of the changes across files so far.
    id_count: u64,
    /// The count of actions recorded so far.
    pub(crate) recorded: usize,
    /// The files that are not open and that a change across files is writing.
    pub(crate) applying: Option<crate::document::edits::Applying>,
    /// The undo or redo of the workspace's file operations that applies off the frame.
    stepping: Option<(work::Work<undo::Report>, undo::Step)>,
}

impl WorkspaceHistory {
    /// Records the action named `name` as the newest.
    pub(crate) fn record(&mut self, name: String, edits: Vec<Change>) {
        self.record_across(name, edits, None);
    }

    /// Records the action named `name` as the newest and shares `id` with documents.
    pub(crate) fn record_across(
        &mut self,
        name: String,
        edits: Vec<Change>,
        id: Option<TransactionId>,
    ) {
        if !edits.is_empty() {
            self.history.record(edits, name, id);
            self.recorded += 1;
        }
    }

    /// Moves the paths under `from` to `to` in each change across files.
    pub(crate) fn relocate(&mut self, from: &str, to: Option<&str>) {
        let Some(to) = to else { return };
        for change in self.history.edits_mut() {
            if let Change::Step { path, .. } | Change::Write { path, .. } = change
                && let Some(moved) = path.relocated(from, to)
            {
                *path = moved;
            }
        }
    }

    /// Moves every path under `from` to `to` where another program moved the folder `from`.
    ///
    /// The history has no action for that move, so an undo of an earlier action acts at the new paths.
    pub(crate) fn follow(&mut self, from: &str, to: &str) {
        for change in self.history.edits_mut() {
            let paths = match change {
                Change::Move { from, to } | Change::Restore { from, to, .. } => vec![from, to],
                Change::Trash { path, .. }
                | Change::Step { path, .. }
                | Change::Write { path, .. } => vec![path],
            };
            for path in paths {
                if let Some(moved) = path.relocated(from, to) {
                    *path = moved;
                }
            }
        }
    }

    /// A new id for a change across files.
    pub(crate) fn next_id(&mut self) -> TransactionId {
        self.id_count += 1;
        TransactionId(self.id_count)
    }

    /// Names the change across files `id`, while an undo can still take it back.
    pub(crate) fn name_of(&self, id: TransactionId) -> Option<&str> {
        self.history.find(id).map(|t| t.before.as_str())
    }

    /// The transaction that an undo takes back, or that a redo makes again where `redo`.
    pub(crate) fn next(&self, redo: bool) -> Option<&Transaction<Change, String>> {
        if redo { self.history.next_redo() } else { self.history.next_undo() }
    }

    /// Names the action that an undo takes back, or that a redo makes again where `redo`.
    pub(crate) fn name(&self, redo: bool) -> Option<&str> {
        let transaction = self.next(redo)?;
        Some(if redo { &transaction.after } else { &transaction.before })
    }
}
