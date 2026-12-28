//! The undo and redo of the workspace's history.
//!
//! A toast refuses an undo where a file has changed since. An undo asks first before it moves work to the Trash or
//! rewrites several files.

use std::path::PathBuf;

use super::{Change, Disk, WorkspaceHistory};
use crate::document::TransactionId;
use crate::document::history::{Applied, Transaction, apply_all};
use crate::system::work::Work;
use crate::window::{Choice, Choices, Confirmation, Modal, Reply, Shared, Subject, Tabs, Window};
use crate::workspace::FilePath;
use crate::workspace::folders::label;
use crate::workspace::paths::{self, under};

/// The paths that a step of the workspace's history moved, each with its destination, or none for the Trash.
pub(crate) type PathMoves = Vec<(FilePath, Option<FilePath>)>;

/// The prompts that an undo of the workspace asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Prompt {
    /// Whether to take back a change that trashes work or rewrites several files.
    Undo(Option<TransactionId>),
    /// Whether an undo in an open file takes back the whole change across files of the id, or only the file's part.
    Scope(TransactionId),
}

/// An undo or a redo of the workspace's history.
pub(crate) struct Step {
    transaction: Transaction<Change, String>,
    /// The place of the transaction in its stack.
    at: usize,
    name: String,
    redo: bool,
    /// The count of actions that the history had recorded as the step started.
    recorded: usize,
}

/// The outcome of the edits of a step.
pub(crate) struct Report {
    applied: Applied<Change>,
    moved: PathMoves,
    failures: Vec<String>,
}

impl WorkspaceHistory {
    /// Undoes the newest action, or redoes the newest undo where `redo`.
    ///
    /// A toast refuses the step where a file has changed since. The step asks first where it would move work to the
    /// Trash or rewrite several files.
    pub(crate) fn undo(&mut self, ctx: &mut Window, redo: bool) -> Option<PathMoves> {
        let transaction = self.next(redo).filter(|_| self.stepping.is_none())?;
        if let Some(why) = refusal((&ctx.tabs, &ctx.folders), transaction, redo) {
            ctx.shared.toasts.push(Err(why));
            return None;
        }
        let rewritten = transaction.edits.iter().filter_map(Change::rewritten).count();
        if !redo && (rewritten > 1 || transaction.edits.iter().any(|c| destroys(&ctx.tabs, c))) {
            self.ask_undo(&mut ctx.modal, None);
            return None;
        }
        self.step(ctx, None, redo)
    }

    /// Undoes the change across files of `id`, or else the newest action.
    ///
    /// Without an id, `redo` makes again the newest action that an undo took back.
    fn step(
        &mut self,
        ctx: &mut Window,
        id: Option<TransactionId>,
        redo: bool,
    ) -> Option<PathMoves> {
        let name = id.map_or_else(|| self.name(redo), |id| self.name_of(id))?.to_string();
        let trash = ctx.shared.platform.trash.clone();
        let (transaction, at, edits) = self.history.take(redo, id)?;
        let step = Step { transaction, at, name, redo, recorded: self.recorded };
        if id.is_none() && edits.iter().all(Change::files_only) {
            let work = Work::start(&ctx.ctx, None, move |job| {
                let mut disk = Disk::new(trash, None);
                let applied = apply_all(edits, &mut disk);
                job.send(Report { applied, moved: disk.moved, failures: disk.failures });
                Ok(())
            });
            self.stepping = Some((work, step));
            return None;
        }
        let mut disk = Disk::new(trash, Some(&mut ctx.tabs));
        let applied = apply_all(edits, &mut disk);
        let Disk { moved, failures, .. } = disk;
        Some(self.finish(&mut ctx.shared, step, Report { applied, moved, failures }))
    }

    /// Handles the reply to an undo's confirmation, and what a step off the frame did once it ends.
    pub(crate) fn poll(&mut self, ctx: &mut Window) -> Option<PathMoves> {
        if let Some(moved) = self.take_reply(ctx) {
            return Some(moved);
        }
        let (work, _) = self.stepping.as_mut()?;
        let report = work.take().pop();
        if report.is_none() && work.outcome().is_none() {
            return None;
        }
        let (_, step) = self.stepping.take()?;
        let Some(report) = report else {
            let verb = if step.redo { "redo" } else { "undo" };
            let why =
                format!("Could not {verb} {}\nThe {verb} stopped before it finished", step.name);
            ctx.shared.toasts.push(Err(why));
            return None;
        };
        Some(self.finish(&mut ctx.shared, step, report))
    }

    /// Puts the transaction of `step` back in the history.
    ///
    /// It tells each failure in a toast. An undo that stopped partway leaves on each stack the edits that it would apply.
    fn finish(&mut self, shared: &mut Shared, step: Step, report: Report) -> PathMoves {
        let Step { transaction, at, name, redo, recorded } = step;
        let verb = if redo { "redo" } else { "undo" };
        let Report { applied, moved, mut failures } = report;
        if let Applied::Part { .. } = applied {
            failures.push(format!("Only part was done, and the rest is left to {verb}"));
        }
        let newer = self.recorded - recorded;
        self.history.settle_under(newer, (transaction, at), applied, name.clone(), redo);
        for why in failures {
            shared.toasts.push(Err(format!("Could not {verb} {name}\n{why}")));
        }
        moved
    }

    /// Whether an undo or a redo of file operations is applying off the frame.
    #[cfg(test)]
    pub(crate) fn undoing(&self) -> bool {
        self.stepping.is_some()
    }

    /// Offers to undo the whole change across files that includes `path`'s step.
    ///
    /// It returns false where the file's own undo takes back all there is to choose, in these cases:
    ///
    /// - the step is not part of a change that the workspace can still take back;
    /// - the file's part of the change was already taken back alone;
    /// - the file is the only one left in the change, which the workspace then forgets.
    pub(crate) fn choose_undo(
        &mut self,
        (tabs, modal, folders): (&Tabs, &mut Modal, &[PathBuf]),
        path: &str,
    ) -> bool {
        let id = tabs.doc(path).and_then(|doc| doc.next_id(false));
        let Some(id) = id else { return false };
        let Some(transaction) = self.history.find(id) else { return false };
        let part = |change: &Change| change.rewritten() == Some(path);
        if !transaction.edits.iter().any(part) {
            return false;
        }
        if transaction.edits.iter().all(part) {
            self.history.retain(id, |change| !part(change));
            return false;
        }
        let count = transaction.edits.iter().filter_map(Change::rewritten).count();
        let title = format!("Undo {}?", transaction.before);
        let detail = format!("It changed {count} files, `{}` among them", label(folders, path));
        let choices = Choices::Choose(format!("Undo in {count} files"), "Only this file".into());
        let confirmation = Confirmation::new(Prompt::Scope(id), title, detail, choices);
        modal.confirm(confirmation.about([Subject::new(path, label(folders, path))]));
        true
    }

    /// Finds the newest action where its one change created the file `path` or moved the file to `path`.
    pub(crate) fn origin(&self, path: &str) -> Option<&Transaction<Change, String>> {
        let transaction = self.next(false).filter(|_| self.stepping.is_none())?;
        match &transaction.edits[..] {
            [Change::Trash { path: at, .. } | Change::Move { from: at, .. }]
                if at.as_str() == path =>
            {
                Some(transaction)
            }
            _ => None,
        }
    }

    /// Whether ⌘Z in the open file `path` asks to undo its [`Self::origin`] because its text has nothing to undo.
    ///
    /// A toast says why where the files have changed since.
    pub(crate) fn offer_origin_undo(
        &self,
        (tabs, modal, folders, shared): (&Tabs, &mut Modal, &[PathBuf], &mut Shared),
        path: &str,
    ) -> bool {
        if tabs.doc(path).is_none_or(|doc| doc.can_undo()) {
            return false;
        }
        let Some(transaction) = self.origin(path) else { return false };
        if let Some(why) = refusal((tabs, folders), transaction, false) {
            shared.toasts.push(Err(why));
            return true;
        }
        let label = |path: &str| label(folders, path);
        let detail = match &transaction.edits[..] {
            [Change::Move { to, .. }] => format!("Moves `{}` back to `{}`", label(path), label(to)),
            [change] if destroys(tabs, change) => {
                format!("Moves `{}` to the Trash with its content", label(path))
            }
            _ => format!("Moves `{}` to the Trash", label(path)),
        };
        let title = format!("Undo {}?", transaction.before);
        let choices = Choices::Confirm("Undo".into());
        modal.confirm(Confirmation::new(Prompt::Undo(None), title, detail, choices));
        true
    }

    /// Asks to confirm an undo that trashes work or rewrites several files.
    ///
    /// The undo is the newest action's where `id` is none, and else that of the change across files of `id`.
    fn ask_undo(&self, modal: &mut Modal, id: Option<TransactionId>) {
        let transaction = match id {
            Some(id) => self.history.find(id),
            None => self.next(false),
        };
        let Some(transaction) = transaction else { return };
        let edits = &transaction.edits;
        let rewritten = edits.iter().filter_map(Change::rewritten).count();
        let trashed: Vec<&str> = (edits.iter())
            .filter_map(|change| match change {
                Change::Trash { path, .. } => Some(paths::name(path)),
                _ => None,
            })
            .collect();
        let detail = match &trashed[..] {
            _ if rewritten > 0 => format!("Rewrites {rewritten} files as they were before it"),
            [name] => format!("Moves `{name}` to the Trash with its content"),
            names => format!("Moves {} items to the Trash with their content", names.len()),
        };
        let title = format!("Undo {}?", transaction.before);
        let choices = Choices::Confirm("Undo".into());
        modal.confirm(Confirmation::new(Prompt::Undo(id), title, detail, choices));
    }

    /// Carries out the undo that the reply to [`Self::ask_undo`] or [`Self::choose_undo`] chose.
    ///
    /// An undo in an open file takes back the whole change across files, or only the file's part.
    fn take_reply(&mut self, ctx: &mut Window) -> Option<PathMoves> {
        let (prompt, Reply { choice, subjects, .. }) = ctx.modal.take()?;
        let id = match prompt {
            Prompt::Undo(id) => return self.step(ctx, id, false),
            Prompt::Scope(id) => id,
        };
        let path = subjects.into_iter().next()?.into_path()?;
        match choice {
            Choice::Action => {
                match self.history.find(id).map(|t| refusal((&ctx.tabs, &ctx.folders), t, false)) {
                    Some(Some(why)) => ctx.shared.toasts.push(Err(why)),
                    Some(None) => return self.step(ctx, Some(id), false),
                    None => {}
                }
            }
            Choice::Other => {
                if let Some(mut text) = ctx.tabs.text(&path) {
                    text.undo(false);
                }
                let part = |change: &Change| change.rewritten() == Some(path.as_str());
                self.history.retain(id, |change| !part(change));
            }
        }
        None
    }
}

/// Explains in the words of a toast why `transaction` cannot apply to the files as they are now.
fn refusal(
    (tabs, folders): (&Tabs, &[PathBuf]),
    transaction: &Transaction<Change, String>,
    redo: bool,
) -> Option<String> {
    let label = |path: &str| label(folders, path);
    let mut whys = (transaction.edits.iter())
        .filter_map(|change| change.refusal(tabs, transaction.id, redo, label));
    let why = whys.next()?;
    let (verb, name) =
        if redo { ("redo", &transaction.after) } else { ("undo", &transaction.before) };
    Some(format!("Could not {verb} {name}\n{why}"))
}

/// Whether `change` moves work to the Trash: a file or folder with content, or an open file with changes.
fn destroys(tabs: &Tabs, change: &Change) -> bool {
    let Change::Trash { path, confirm: true } = change else { return false };
    let has_content = match std::fs::metadata(path) {
        Ok(meta) if meta.is_dir() => {
            // A folder that cannot be read may contain work.
            std::fs::read_dir(path).map_or(true, |mut d| d.next().is_some())
        }
        Ok(meta) => meta.len() > 0,
        Err(_) => false,
    };
    has_content || tabs.iter().any(|tab| tabs.tab_dirty(tab) && under(tab.path(), path))
}
