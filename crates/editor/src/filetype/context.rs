//! The contexts that the tools of a kind of file run in.
//!
//! A row of [`super::filetypes!`] names its context. The search for the candidates reads many folders, so the search
//! runs off the frame. The window keeps the candidates that a search found.

use crate::workspace::FilePath;
use std::path::{Path, PathBuf};

/// The context of a kind of file.
pub struct Context {
    /// The noun that the palette names a context by, such as `environment`.
    pub noun: &'static str,
    /// The item where nothing is found, such as `No venv`, or none where the item hides, as in a root module.
    pub none: Option<&'static str>,
    /// Whether the candidates differ by the file's own folder.
    pub by_module: bool,
    /// Whether the tool finds its context by itself.
    ///
    /// - The implied context is the one that the tool's own search finds, and the launch does not name it.
    /// - Only a pick by hand reaches the launch.
    /// - The item shows only where a context is found.
    pub own_search: bool,
    /// Finds the candidates in a project's folder for the files of a folder within it.
    pub find: fn(&Path, &Path) -> Contexts,
    /// The arguments and environment of a server that reads the context at its launch.
    pub launch: Option<fn(&Path) -> Launch>,
    /// The folder below a context that has its programs.
    pub bin: Option<&'static str>,
    /// Whether every project on the machine shares the context at a path.
    pub installed: fn(&Path) -> bool,
    /// Names what runs from the context on the second line of the card.
    pub uses: fn(&Uses) -> Option<String>,
    /// The row that picks a context which the search did not find.
    pub other: Option<Other>,
}

/// The row of a card that picks a context by the platform's open panel.
pub struct Other {
    /// The row's words, such as `Choose venv…`.
    pub label: &'static str,
    /// Describes the context at a path in a project's folder.
    pub candidate: fn(&Path, &Path) -> Option<Candidate>,
}

/// The contexts that a file could have, and the one that the project implies.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Contexts {
    pub candidates: Vec<Candidate>,
    /// The place in `candidates` of the one that the project implies.
    pub implied: Option<usize>,
    /// The file that implies it, such as `uv.lock`.
    pub by: Option<String>,
}

/// A context that a file's tools could run in.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub path: PathBuf,
    /// Its path in the project's folder.
    pub name: String,
    /// The item's text where it is in use, such as `.venv (3.12)`.
    pub item: String,
    /// The words at the right end of its row, such as `3.12.4`.
    pub detail: String,
    /// Whether every project on the machine shares it.
    ///
    /// Homebrew's Python is one.
    /// Its folder has other programs too, so the folder is not watched, and its tools give way to those on the `PATH`.
    pub installed: bool,
}

/// The arguments and environment that a server or a kernel gets from its context at launch.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Launch {
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// The names that the second line of the card may use.
pub struct Uses<'a> {
    /// The folder of the file within the project, such as `modules/vpc`.
    pub module: &'a str,
    /// The name of the context in use.
    pub context: &'a str,
    pub server: Option<&'a str>,
    pub formatter: Option<&'a str>,
}

impl Contexts {
    /// Names the candidate at `path`.
    pub fn name(&self, path: &Path) -> Option<&str> {
        Some(self.candidates.get(self.place(path)?)?.name.as_str())
    }

    /// Locates `path` among the candidates.
    pub fn place(&self, path: &Path) -> Option<usize> {
        self.candidates.iter().position(|candidate| candidate.path == path)
    }
}

/// Names `path` within `folder` or gives the whole path outside it.
pub fn name_in(folder: &Path, path: &Path) -> String {
    FilePath::from(path.strip_prefix(folder).unwrap_or(path)).to_string()
}

/// Lists the folders up to `depth` deep below `folder` that `keep` keeps.
///
/// - The search goes into a kept folder too, since a solution may have others below it.
/// - The search skips `.git`, `node_modules` and `site-packages`, which have no context of their own.
pub fn folders_below(folder: &Path, depth: usize, keep: &dyn Fn(&Path) -> bool) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut level = vec![folder.to_path_buf()];
    for _ in 0..=depth {
        let mut next = Vec::new();
        for dir in level {
            if keep(&dir) {
                found.push(dir.clone());
            }
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                let skipped = name == ".git" || name == "node_modules" || name == "site-packages";
                if !skipped && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    next.push(entry.path());
                }
            }
        }
        level = next;
    }
    found.sort();
    found
}
