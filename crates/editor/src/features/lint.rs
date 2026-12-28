//! Lints each open file whose kind has a [`Linter`] and no language server.
//!
//! Each version of a document is linted once. A small text is linted on the frame and a large one off it, with at
//! most one lint of a document under way. What a linter finds goes into the diagnostics under [`LINT`], and so it
//! is squiggled, chipped and tallied as a server's findings are.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use ropey::Rope;

use crate::document::diagnostics::{Diagnostic, DiagnosticStore, FileDiagnostics};
use crate::document::{Doc, DocId};
use crate::filetype::Linter;
use crate::system::Limits;
use crate::system::work::Work;
use crate::system::{Revision, Seen};
use crate::window::{Extension, Tabs, Window};
use crate::workspace::FilePath;

/// The key of the linters' diagnostics among those of every writer.
pub(crate) const LINT: &str = "lint";

/// The parts of the window that a lint writes to or starts work with.
type Writes<'a> = (&'a mut DiagnosticStore, &'a egui::Context, &'a Limits);

#[derive(Default)]
pub(crate) struct Lints {
    /// The path and version of each document that was last linted, or that the lint under way reads.
    linted: HashMap<DocId, (FilePath, i32)>,
    /// The lint of each large text that runs off the frame.
    running: HashMap<DocId, Work<Vec<Diagnostic>>>,
    /// The revision of the settings that the texts were last linted under.
    settings: Seen<Revision>,
    /// The revision of the tabs that the lints last let go of closed documents at.
    reconciled: Seen<Revision>,
    /// The hash of the documents and their versions that the lints were last brought up to date with.
    stamp: Seen<u64>,
}

impl Lints {
    /// Hashes each document's path, version and kind.
    fn stamp(tabs: &Tabs) -> u64 {
        let mut hasher = DefaultHasher::new();
        tabs.revision().hash(&mut hasher);
        tabs.docs()
            .for_each(|doc| (doc.id(), doc.path(), doc.version(), doc.kind()).hash(&mut hasher));
        hasher.finish()
    }

    /// Stores what each lint found if the document did not change while the lint ran.
    fn pump(&mut self, window: &mut Window) {
        let (tabs, diagnostics) = (&window.tabs, &mut window.diagnostics);
        self.running.retain(|id, work| {
            let found = work.take().pop();
            if found.is_none() && work.outcome().is_none() {
                return true;
            }
            let (Some(doc), Some((path, version))) = (tabs.documents.get(*id), self.linted.get(id))
            else {
                return false;
            };
            match found.filter(|_| doc.path() == path && doc.version() == *version) {
                Some(found) => diagnostics.set(LINT, path, file(*version, found)),
                // A lint that failed or read an older text is run again for the text as it is now.
                None => _ = self.linted.remove(id),
            }
            false
        });
    }

    /// Lints `doc` with `linter` once its path or version changed since its last lint.
    fn lint(&mut self, (diagnostics, ctx, limits): Writes<'_>, doc: &Doc, linter: Linter) {
        let (id, path, version) = (doc.id(), doc.path(), doc.version());
        let last = self.linted.get(&id);
        if last.is_some_and(|(p, v)| p == path && *v == version) || self.running.contains_key(&id) {
            return;
        }
        if let Some((old, _)) = last.filter(|(p, _)| p != path) {
            diagnostics.clear(LINT, old);
        }
        self.linted.insert(id, (path.clone(), version));
        if doc.text().len_bytes() <= limits.frame_bytes {
            let found = lines(doc.text(), |lines| linter(path, lines));
            diagnostics.set(LINT, path, file(version, found));
            return;
        }
        let (text, path) = (doc.text().clone(), path.to_string());
        let work = Work::start(ctx, Some(limits.background), move |job| {
            job.send(lines(&text, |lines| linter(&path, lines)));
            Ok(())
        });
        self.running.insert(id, work);
    }
}

impl Extension for Lints {
    /// Lets go of the closed documents and lints each changed document.
    fn reconcile(&mut self, window: &mut Window) {
        let (tabs, diagnostics) = (&window.tabs, &mut window.diagnostics);
        if self.reconciled.changed(tabs.revision()) {
            let open = |id: &DocId| tabs.documents.get(*id).is_some();
            self.linted.retain(|id, _| open(id));
            self.running.retain(|id, _| open(id));
            diagnostics.retain(LINT, |path| tabs.documents.id(path).is_some());
        }
        self.pump(window);
        if self.settings.changed(window.shared.settings.revision()) {
            self.linted.clear();
            self.stamp.forget();
        }
        if !self.stamp.changed(Lints::stamp(&window.tabs)) && self.running.is_empty() {
            return;
        }
        let Window { tabs, diagnostics, ctx, shared, .. } = window;
        for doc in tabs.docs() {
            match doc.kind().and_then(|kind| kind.filetype().lint) {
                Some(linter) => self.lint((diagnostics, ctx, &shared.limits), doc, linter),
                None => {
                    if let Some((path, _)) = self.linted.remove(&doc.id()) {
                        diagnostics.clear(LINT, &path);
                    }
                }
            }
        }
    }
}

/// The diagnostics that a linter found in the version `version` of a text.
fn file(version: i32, found: Vec<Diagnostic>) -> FileDiagnostics {
    FileDiagnostics { version, utf16: false, tallied: true, found }
}

/// Calls `each` with the lines of `text` without their ends.
fn lines<T>(text: &Rope, each: impl FnOnce(&[&str]) -> T) -> T {
    let text = text.to_string();
    each(&text.lines().collect::<Vec<_>>())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{opened_in, retype, until};

    fn headlines(app: &crate::window::Root, path: &str) -> Vec<(usize, String)> {
        let found = app.diagnostics.of(path).filter(|(key, _)| *key == LINT);
        let found = found.flat_map(|(_, file)| &file.found);
        found.map(|d| (d.start.0, d.why.headline.clone())).collect()
    }

    #[test]
    fn a_play_script_is_linted_as_it_opens_and_again_as_it_is_edited() {
        let script = "open a.rs\nshoot one\n";
        let (screen, mut app) = opened_in("lint", &[("s.play.ded", script)], "s.play.ded");
        let path = app.at("s.play.ded");
        until(&screen, &mut app, |app| !headlines(app, &path).is_empty());
        assert_eq!(headlines(&app, &path), [(1, "Unknown step `shoot`".to_string())]);
        assert!(app.diagnostics.has_tallied(&path));
        retype(&mut app.text(&path), "open a.rs\nshot one\n");
        until(&screen, &mut app, |app| headlines(app, &path).is_empty());
        assert!(!app.diagnostics.has_tallied(&path));
    }

    #[test]
    fn a_file_of_a_kind_without_a_linter_is_not_linted() {
        let (screen, mut app) = opened_in("unlinted", &[("a.txt", "shoot one\n")], "a.txt");
        let path = app.at("a.txt");
        for _ in 0..3 {
            screen.draw(Vec::new(), |ui| app.draw(ui));
        }
        assert!(headlines(&app, &path).is_empty());
    }
}
