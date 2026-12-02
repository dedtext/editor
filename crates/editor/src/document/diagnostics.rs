//! The diagnostics that every writer gives each file.
//!
//! A writer puts its own diagnostics under its key and the file's path, and replaces them whole.
//! These read the merged diagnostics:
//!
//!   - [`crate::window::Window::found`], which turns the diagnostics of an open file into the squiggles and chips of
//!     its code view and of its notebook cells;
//!   - the status line's tally;
//!   - the marks of the file tree.
//!
//! Diagnostics that are not tallied, such as the failures of runs, only squiggle their lines.

use std::collections::{BTreeMap, BTreeSet};

use ropey::Rope;

use ui::code::{Explanation, Meaning, Severity};

use crate::document::Position;
use crate::system::Revision;

/// A diagnostic of a writer in a file.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Diagnostic {
    /// Its first place by line and column from 0.
    pub start: Position,
    pub end: Position,
    pub severity: Severity,
    /// Whether it describes the file as last saved rather than the version of its [`FileDiagnostics`].
    pub saved: bool,
    pub why: Explanation,
}

impl Diagnostic {
    pub(crate) fn meaning(&self) -> Meaning {
        self.severity.meaning(self.why.clone())
    }

    pub(crate) fn error(&self) -> bool {
        self.severity == Severity::Error
    }

    /// Whether the tally and the file tree count it.
    pub(crate) fn in_tally(&self) -> bool {
        self.severity <= Severity::Warning
    }
}

/// One writer's diagnostics of one file.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FileDiagnostics {
    pub version: i32,
    /// Whether their columns count UTF-16 units rather than chars.
    pub utf16: bool,
    /// Whether they count in the tally and the marks of the file tree.
    pub tallied: bool,
    pub found: Vec<Diagnostic>,
}

/// A store of the diagnostics of every writer.
#[derive(Default)]
pub(crate) struct DiagnosticStore {
    found: BTreeMap<String, BTreeMap<&'static str, FileDiagnostics>>,
    /// The files whose diagnostics changed since [`DiagnosticStore::take_changed`] last took them.
    changed_paths: BTreeSet<String>,
    /// A count that changes only when some file's diagnostics change.
    revision: Revision,
}

impl DiagnosticStore {
    /// Makes `file` the diagnostics of the writer `key` in `path`, and counts a change only where they differ.
    pub(crate) fn set(&mut self, key: &'static str, path: &str, file: FileDiagnostics) {
        let old = self.found.get(path).and_then(|files| files.get(key));
        if old.map_or(file.found.is_empty(), |old| *old == file) {
            return;
        }
        match file.found.is_empty() {
            true => self.remove(key, path),
            false => _ = self.found.entry(path.to_string()).or_default().insert(key, file),
        }
        self.touch(path);
    }

    /// Drops the diagnostics of the writer `key` in `path`.
    pub(crate) fn clear(&mut self, key: &'static str, path: &str) {
        if self.found.get(path).is_some_and(|files| files.contains_key(key)) {
            self.remove(key, path);
            self.touch(path);
        }
    }

    /// Drops the diagnostics of the writer `key` in each file that `keep` refuses.
    pub(crate) fn retain(&mut self, key: &'static str, keep: impl Fn(&str) -> bool) {
        let stale: Vec<String> = (self.found.iter())
            .filter(|(path, files)| files.contains_key(key) && !keep(path))
            .map(|(path, _)| path.clone())
            .collect();
        for path in stale {
            self.remove(key, &path);
            self.touch(&path);
        }
    }

    /// Removes the diagnostics of the writer `key` in `path`, and the entry of `path` once it has none.
    fn remove(&mut self, key: &'static str, path: &str) {
        let Some(files) = self.found.get_mut(path) else { return };
        files.remove(key);
        if files.is_empty() {
            self.found.remove(path);
        }
    }

    /// Notes that the diagnostics of `path` changed.
    fn touch(&mut self, path: &str) {
        self.revision.bump();
        if !self.changed_paths.contains(path) {
            self.changed_paths.insert(path.to_string());
        }
    }

    /// A count that changes only when some file's diagnostics change.
    pub(crate) fn revision(&self) -> Revision {
        self.revision
    }

    /// Takes the files whose diagnostics changed, so that their squiggles are found again.
    pub(crate) fn take_changed(&mut self) -> BTreeSet<String> {
        std::mem::take(&mut self.changed_paths)
    }

    /// Lists the diagnostics of every writer in `path`.
    pub(crate) fn of<'a>(
        &'a self,
        path: &str,
    ) -> impl Iterator<Item = (&'static str, &'a FileDiagnostics)> {
        let files = self.found.get(path).into_iter().flatten();
        files.map(|(key, file)| (*key, file))
    }

    /// Lists the diagnostics of every writer that the tally counts.
    fn tallied_files(&self) -> impl Iterator<Item = (&String, &FileDiagnostics)> {
        let files =
            self.found.iter().flat_map(|(path, files)| files.values().map(move |f| (path, f)));
        files.filter(|(_, file)| file.tallied)
    }

    /// The diagnostics in `path` that the tally counts.
    pub(crate) fn tallied<'a>(&'a self, path: &str) -> impl Iterator<Item = &'a Diagnostic> {
        let files = self.of(path).filter(|(_, file)| file.tallied);
        files.flat_map(|(_, file)| &file.found).filter(|d| d.in_tally())
    }

    /// The diagnostics that the tally counts in every file.
    pub(crate) fn every_tallied(&self) -> impl Iterator<Item = (&String, &Diagnostic)> {
        let found =
            self.tallied_files().flat_map(|(path, file)| file.found.iter().map(move |d| (path, d)));
        found.filter(|(_, d)| d.in_tally())
    }

    /// The files that have diagnostics that the tally counts.
    pub(crate) fn paths(&self) -> impl Iterator<Item = &String> {
        self.found.keys().filter(|path| self.has_tallied(path))
    }

    /// Whether `path` has diagnostics that the tally counts.
    pub(crate) fn has_tallied(&self, path: &str) -> bool {
        self.tallied(path).next().is_some()
    }
}

/// A failure at the line `line` of `text`.
pub(crate) fn line_failure(text: &Rope, line: usize, message: &str) -> Diagnostic {
    let line_text = text.get_line(line).map(String::from).unwrap_or_default();
    let line_text = line_text.trim_end_matches(['\n', '\r']);
    let indent = line_text.chars().take_while(|c| c.is_whitespace()).count();
    let (start, end) = ((line, indent), (line, line_text.chars().count()));
    Diagnostic {
        start,
        end,
        severity: Severity::Error,
        saved: false,
        why: Explanation::from(message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SERVER: &str = "server";
    const RUNNER: &str = "runner";
    const NOTEBOOK: &str = "notebook";

    fn file(severity: Severity, tallied: bool) -> FileDiagnostics {
        let why = Explanation::from("Failed");
        let found = Diagnostic { start: (0, 0), end: (0, 1), severity, saved: false, why };
        FileDiagnostics { version: 0, utf16: false, tallied, found: vec![found] }
    }

    #[test]
    fn the_failures_of_runs_and_cells_squiggle_but_are_not_tallied() {
        let mut diagnostics = DiagnosticStore::default();
        diagnostics.set(RUNNER, "/a.py", file(Severity::Error, false));
        diagnostics.set(NOTEBOOK, "/a.py", file(Severity::Error, false));
        assert_eq!(diagnostics.of("/a.py").count(), 2);
        assert_eq!(diagnostics.tallied("/a.py").count(), 0);
        assert_eq!(diagnostics.every_tallied().count(), 0);
        assert_eq!(diagnostics.paths().count(), 0);
        assert!(!diagnostics.has_tallied("/a.py"));
    }

    #[test]
    fn the_revision_changes_only_when_diagnostics_change() {
        let mut diagnostics = DiagnosticStore::default();
        let start = diagnostics.revision();
        diagnostics.set(SERVER, "/a.py", file(Severity::Error, true));
        let set = diagnostics.revision();
        assert_ne!(set, start);
        diagnostics.set(SERVER, "/a.py", file(Severity::Error, true));
        diagnostics.clear(RUNNER, "/a.py");
        diagnostics.retain(SERVER, |_| true);
        assert_eq!(diagnostics.revision(), set, "the same diagnostics change nothing");
        diagnostics.retain(SERVER, |_| false);
        assert_ne!(diagnostics.revision(), set);
        assert_eq!(diagnostics.of("/a.py").count(), 0);
    }

    #[test]
    fn a_server_diagnostic_is_tallied_beside_a_failed_run() {
        let mut diagnostics = DiagnosticStore::default();
        diagnostics.set(RUNNER, "/a.py", file(Severity::Error, false));
        diagnostics.set(SERVER, "/a.py", file(Severity::Warning, true));
        assert_eq!(diagnostics.of("/a.py").count(), 2);
        let found: Vec<_> =
            diagnostics.every_tallied().map(|(path, d)| (path.as_str(), d.error())).collect();
        assert_eq!(found, [("/a.py", false)]);
        assert!(diagnostics.has_tallied("/a.py"));
    }
}
