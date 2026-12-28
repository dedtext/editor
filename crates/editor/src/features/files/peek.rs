//! The folders that the tree opens for as long as the files inside them are on screen.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use crate::features::files::tree::FileTree;
use crate::window::Tabs;
use crate::workspace::{FilePath, files, folders, paths};

/// The files on screen and the folders that are open only to show them.
///
/// The saved layout leaves these folders out.
#[derive(Default)]
pub(crate) struct Peek {
    /// The files of the tree that the panes show.
    ///
    /// A pane that turns to a tab outside the tree, such as a terminal, keeps its last file while that file has a tab.
    files: BTreeSet<FilePath>,
    /// The folders around `files`, less those that a person closed since.
    pub(crate) folders: BTreeSet<String>,
    /// Whether the next change of `files` comes from a click or a key in the tree.
    from_tree: bool,
    /// The file whose row the tree scrolls to once it shows one.
    pub(crate) scroll: Option<FilePath>,
    /// Whether `folders` changed since the rows were last built.
    pub(crate) changed: bool,
}

impl FileTree {
    /// Whether the folder `path` is open.
    pub(crate) fn is_open(&self, path: &str) -> bool {
        self.layout.unfolded.contains(path) || self.peek.folders.contains(path)
    }

    /// Opens the folder `path` for a person and keeps the folders around it.
    pub(crate) fn unfold(&mut self, path: &str) {
        self.keep(path);
        self.peek.folders.remove(path);
        self.layout.unfolded.insert(path.to_string());
    }

    /// Closes the folder `path`, and returns false where it was already closed.
    pub(crate) fn fold(&mut self, path: &str) -> bool {
        self.peek.scroll = None;
        let peeked = self.peek.folders.remove(path);
        self.layout.unfolded.remove(path) || peeked
    }

    /// Keeps the peeked folders around `path` open after the files on screen change.
    pub(crate) fn keep(&mut self, path: &str) {
        for folder in paths::ancestors(path) {
            if let Some(folder) = self.peek.folders.take(folder) {
                self.layout.unfolded.insert(folder);
            }
        }
    }

    /// Notes that a click or a key in the tree opens the file `path`.
    ///
    /// The rows then stay where they are under the pointer, and a file other than those on screen keeps its folders.
    pub(crate) fn pick(&mut self, path: &str) {
        if !self.peek.files.iter().any(|file| **file == *path) {
            self.keep(path);
        }
        self.peek.from_tree = true;
    }

    /// Opens the folder among `folders` that contains `path`, and the folders around `path` while it is on screen.
    pub(crate) fn peek_at(&mut self, path: &str, folders: &[PathBuf]) {
        self.peek.files.retain(|file| **file != *path);
        if let Some(section) = folders::innermost(folders, path) {
            self.layout.folded.remove(FilePath::from(section).as_str());
        }
    }

    /// Opens the folders around each file that `tabs` newly shows, and closes those peeked for files no longer shown.
    ///
    /// A file opened from the tree closes nothing until the files on screen next change.
    pub(crate) fn follow(&mut self, tabs: &Tabs, folders: &[PathBuf]) {
        let from_tree = std::mem::take(&mut self.peek.from_tree);
        let section = |path: &str| {
            folders::innermost(folders, path).filter(|_| paths::on_disk(path)).map(FilePath::from)
        };
        let mut files = BTreeSet::new();
        for pane in tabs.panes().iter() {
            match pane.active_tab().map(|tab| tab.path()).filter(|path| section(path).is_some()) {
                Some(path) => _ = files.insert(path.clone()),
                None => {
                    let has_tab = |file: &&FilePath| pane.tabs.iter().any(|t| t.path() == *file);
                    files.extend(self.peek.files.iter().filter(has_tab).cloned());
                }
            }
        }
        if files == self.peek.files {
            return;
        }
        let last = std::mem::replace(&mut self.peek.files, files);
        self.peek.scroll = None;
        if from_tree {
            return;
        }
        let files = &self.peek.files;
        let mut open = std::mem::take(&mut self.peek.folders);
        let count = open.len();
        open.retain(|folder| files.intersection(&last).any(|file| paths::under(file, folder)));
        self.peek.changed |= open.len() != count;
        for file in files.difference(&last) {
            let Some(section) = section(file) else { continue };
            for folder in paths::ancestors(file).filter(|folder| folder.len() > section.len()) {
                self.peek.changed |= open.insert(folder.to_string());
            }
        }
        let active = tabs.active_path().filter(|path| files.contains(*path));
        let shown = active.into_iter().chain(files).find(|file| !last.contains(*file));
        (self.peek.scroll, self.peek.folders) = (shown.cloned(), open);
    }
}

impl Peek {
    /// Replaces each path with what `moved` returns for it.
    pub(crate) fn relocate(&mut self, moved: impl Fn(&str) -> Option<String>) {
        self.files = self.files.iter().filter_map(|file| moved(file)).map(FilePath::from).collect();
        self.folders = self.folders.iter().filter_map(|folder| moved(folder)).collect();
    }
}

/// Computes the scrolls that keep the rows on screen in place as `old` becomes `new`.
///
/// `scrolls` has the scroll of each section over `old`. A section whose rows on screen are all gone is left out.
pub(crate) fn steady_scrolls(
    (old, new): (&[files::Row], &[files::Row]),
    scrolls: &BTreeMap<String, f32>,
) -> BTreeMap<String, f32> {
    let new = bodies(new);
    let steady = |(section, rows): (&str, &[files::Row])| {
        let scroll = *scrolls.get(section)?;
        let places = new.get(section)?.iter().enumerate();
        let places: BTreeMap<_, _> =
            places.filter_map(|(at, row)| Some((row.path()?, at))).collect();
        let (from, to) = (rows.iter().enumerate().skip(scroll as usize))
            .find_map(|(at, row)| Some((at, *places.get(row.path()?)?)))?;
        Some((section.to_string(), scroll + to as f32 - from as f32))
    };
    bodies(old).into_iter().filter_map(steady).collect()
}

/// Finds the rows under the header of each section of `rows`.
fn bodies(rows: &[files::Row]) -> BTreeMap<&str, &[files::Row]> {
    let header = |row: &files::Row| matches!(row.item, files::Item::Section(..));
    let sections = rows.chunk_by(|_, next| !header(next));
    sections.filter_map(|rows| Some((rows.first()?.path()?, &rows[1..]))).collect()
}
