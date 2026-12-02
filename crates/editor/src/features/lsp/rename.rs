//! Renaming the name at the caret by its server in every file.
//!
//! A form asks for the new name, offering the name that the server says is there, and [`LanguageServers::apply`]
//! applies the server's edits. Nothing is edited where an open file that they edit changed after the rename was sent.

use std::collections::HashMap;
use std::ops::Range;

use egui::Ui;
use ropey::Rope;

use crate::document::edits::{FileEdits, Messages};
use crate::document::{Doc, doc};
use crate::features::lsp::{self, FileEdit, LanguageServers};
use crate::filetype::Kind;
use crate::window::{Tabs, Window};
use crate::workspace::FilePath;
use crate::workspace::folders;

const RENAME: Messages = Messages {
    name: "Rename Symbol",
    changed: "changed after the rename was sent",
    done: "Renamed in",
    unfinished: "Could not finish the rename",
    left: "The rename left these files as they were",
};

pub(crate) enum Renaming {
    /// The rename starts at char `at` of the file of `path`, and is sent once its server has the file's text.
    Start { path: FilePath, at: usize },
    /// The editor asks the server what can be renamed at `at` in the file at `version`.
    Preparing { path: FilePath, version: i32, at: lsp::Position },
    /// The form asks for the new name of the name at `at`, selecting the chars of `focus` once.
    Naming {
        path: FilePath,
        version: i32,
        at: lsp::Position,
        name: String,
        focus: Option<Range<usize>>,
    },
    /// The request for the edits was sent when the open files that the server knew were at `versions`.
    Sent { path: FilePath, version: i32, versions: HashMap<FilePath, i32> },
}

impl LanguageServers {
    /// Asks to rename the name at the caret of `view`.
    pub(crate) fn ask_rename(&mut self, tabs: &mut Tabs, view: crate::focus::ViewId) {
        let selection = tabs.selection(view);
        let caret = selection.and_then(|s| Some(s.text_ranges()?.ranges.first()?.1));
        if let Some(caret) = caret {
            self.rename_at(tabs.path(view).map_or("", FilePath::as_str), caret);
        }
    }

    /// Starts renaming the name at char `at` of `path`.
    pub(crate) fn rename_at(&mut self, path: &str, at: usize) {
        self.renaming = Some(Renaming::Start { path: path.into(), at });
    }

    /// Sends a pending rename once its server has the file's text.
    pub(crate) fn renames(&mut self, ctx: &mut Window) {
        match self.renaming.take() {
            Some(Renaming::Start { path, at }) => self.prepare(ctx, path, at),
            renaming => self.renaming = renaming,
        }
    }

    /// Drops a rename in a file of `kind` that waits on its server.
    pub(super) fn forget_rename(&mut self, tabs: &Tabs, kind: Kind) {
        if self.renamed_path().is_some_and(|path| tabs.kind(path) == Some(kind)) {
            self.renaming = None;
        }
    }

    /// Reports which file the current rename is in.
    pub(super) fn renamed_path(&self) -> Option<&str> {
        match self.renaming.as_ref()? {
            Renaming::Start { path, .. } | Renaming::Preparing { path, .. } => Some(path),
            Renaming::Naming { path, .. } | Renaming::Sent { path, .. } => Some(path),
        }
    }

    /// Queries the server of `path` for what can be renamed at char `at`, or opens the form where it does not say.
    fn prepare(&mut self, ctx: &mut Window, path: FilePath, at: usize) {
        let synced = self.synced(&ctx.tabs, &path);
        let Some((doc, server)) = self.served_mut(ctx, &path) else { return };
        let Some(prepares) = server.renames() else {
            let name = server.program();
            let why = format!("{name} cannot rename");
            return ctx.shared.toasts.push(Err(why));
        };
        if !synced {
            self.renaming = Some(Renaming::Start { path, at });
            return ctx.ctx.request_repaint();
        }
        let (version, position) = (doc.version(), doc::position(doc.text(), at, server.utf16));
        if prepares {
            server.prepare_rename(&path, version, position);
            self.renaming = Some(Renaming::Preparing { path, version, at: position });
            return;
        }
        let word = word(doc.text(), at);
        match word.is_empty() {
            true => ctx.shared.toasts.push(Err("Put the cursor on a symbol to rename it".into())),
            false => {
                let name = doc.text().slice(word).to_string();
                self.renaming = Some(naming(path, version, position, name));
            }
        }
    }

    /// Handles what the server said can be renamed in `path` at `version`.
    pub(super) fn prepared(
        &mut self,
        ctx: &mut Window,
        path: FilePath,
        version: i32,
        name: Result<Option<(lsp::Position, lsp::Position, Option<String>)>, String>,
    ) {
        let Some(Renaming::Preparing { at, .. }) = self.renaming.take_if(|r| {
            matches!(r, Renaming::Preparing { path: p, version: v, .. } if *p == path && *v == version)
        }) else {
            return;
        };
        let Some(doc) = ctx.tabs.doc(&path).filter(|d| d.version() == version) else { return };
        let char_at = |at| self.char_at(ctx, doc, at);
        let span = match name {
            Err(why) => return ctx.shared.toasts.push(Err(why)),
            Ok(None) => word(doc.text(), char_at(at)),
            Ok(Some((_, _, Some(placeholder)))) => {
                return self.renaming = Some(naming(path, version, at, placeholder));
            }
            Ok(Some((start, end, None))) => char_at(start)..char_at(end).max(char_at(start)),
        };
        let name = doc.text().slice(span).to_string();
        self.renaming = Some(naming(path, version, at, name));
    }

    /// Shows the form that asks for the new name, and sends the rename once it is entered.
    pub(crate) fn rename_form(&mut self, ui: &mut Ui, ctx: &mut Window) {
        let Some(Renaming::Naming { name, focus, .. }) = &mut self.renaming else { return };
        let mut open = true;
        let blocker = name.trim().is_empty().then_some(("Enter a name", ""));
        let submit =
            ui::modal::form(ui, &mut open, ("Rename Symbol", ""), ("Rename", blocker), |ui| {
                ui::modal::name(ui, name, focus.take());
            });
        if submit {
            let Some(Renaming::Naming { path, version, at, name, .. }) = self.renaming.take()
            else {
                return;
            };
            self.send_rename(ctx, path, version, at, name.trim());
        } else if !open {
            self.renaming = None;
        }
    }

    /// Requests that the server of `path` rename the name at `at` of the file at `version` to `name`.
    fn send_rename(
        &mut self,
        ctx: &mut Window,
        path: FilePath,
        version: i32,
        at: lsp::Position,
        name: &str,
    ) {
        let Some(doc) = ctx.tabs.doc(&path) else { return };
        if name.is_empty() {
            return;
        } else if doc.version() != version || !self.synced(&ctx.tabs, &path) {
            let label = folders::label(&ctx.folders, &path);
            return ctx
                .shared
                .toasts
                .push(Err(format!("`{label}` changed before the rename was sent")));
        }
        let id = ctx.server_id(&path);
        let served = |d: &&Doc| ctx.server_id(d.path()) == id;
        let docs = ctx.tabs.docs();
        let docs = docs.filter(|d| served(d) && self.synced(&ctx.tabs, d.path()));
        let versions: HashMap<FilePath, i32> =
            docs.map(|d| (d.path().clone(), d.version())).collect();
        let Some(server) = id.and_then(|id| self.server_mut(&id)) else { return };
        server.rename(&path, version, at, name);
        self.renaming = Some(Renaming::Sent { path, version, versions });
    }

    /// Applies the edits of the rename requested for `path` at `version`, or says why they cannot be applied.
    pub(super) fn renamed(
        &mut self,
        ctx: &mut Window,
        path: FilePath,
        version: i32,
        edits: Result<Vec<FileEdit>, String>,
    ) {
        let Some(Renaming::Sent { versions, .. }) = self.renaming.take_if(|r| {
            matches!(r, Renaming::Sent { path: p, version: v, .. } if *p == path && *v == version)
        }) else {
            return;
        };
        let files = match edits {
            Ok(files) if files.iter().all(|f| f.edits.is_empty()) => {
                let name = ctx.server_id(&path).map_or("The server", |id| id.2);
                return ctx.shared.toasts.push(Ok(format!("{name} found nothing to rename")));
            }
            Ok(files) => files,
            Err(why) => return ctx.shared.toasts.push(Err(format!("Could not rename\n{why}"))),
        };
        let utf16 = self.utf16(ctx, &path);
        // An open file must be at the version that the server knew, and at the one that it names where it names one.
        let files = files.into_iter().map(|FileEdit { path, version, edits }| {
            let known = versions.get(&path).copied();
            let version = known.filter(|k| version.is_none_or(|v| v == *k));
            FileEdits { version, path, edits, replaces: None }
        });
        let (egui, tabs) = (&ctx.ctx, (&mut ctx.tabs, &ctx.folders[..]));
        if let Err(why) = ctx.workspace.apply(egui, tabs, (files.collect(), utf16), RENAME) {
            ctx.shared.toasts.push(Err(format!("Could not rename\n{why}")));
        }
    }
}

/// The form that asks for the new name of the name at `at`, offering `name` with every char of it selected.
fn naming(path: FilePath, version: i32, at: lsp::Position, name: String) -> Renaming {
    let focus = Some(0..name.chars().count());
    Renaming::Naming { path, version, at, name, focus }
}

/// Finds the letters, digits and underscores around char `at` in `text`.
pub(super) fn word(text: &Rope, at: usize) -> Range<usize> {
    let wordy = |c: char| c.is_alphanumeric() || c == '_';
    let at = at.min(text.len_chars());
    let start = at - text.chars_at(at).reversed().take_while(|&c| wordy(c)).count();
    start..at + text.chars_at(at).take_while(|&c| wordy(c)).count()
}
