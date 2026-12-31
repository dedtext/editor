//! The changed files of the repository that a diff is open on.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use super::read::Body;
use super::{Git, Repo};
use crate::document::Doc;
use crate::system::Revision;
use crate::window::Window;
use crate::workspace::{FilePath, paths};

/// The relation of a changed file to git's index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Tracking {
    Tracked,
    Conflict,
    Untracked,
}

/// A file that differs from the last commit.
#[derive(Clone, Debug)]
pub(crate) struct Changed {
    pub(crate) path: FilePath,
    pub(crate) tracking: Tracking,
    /// Whether every change is staged, or none where only some of them are.
    pub(crate) staged: Option<bool>,
    pub(crate) body: Body,
    /// Whether the file is not on disk.
    pub(crate) gone: bool,
}

impl Changed {
    /// Counts the lines added and removed since the last commit, or none for an untracked file.
    pub(crate) fn counts(&self) -> (usize, usize) {
        match &self.body {
            Body::Lines(found) if self.tracking != Tracking::Untracked => {
                (found.added, found.removed)
            }
            _ => (0, 0),
        }
    }

    pub(crate) fn untracked(&self) -> bool {
        self.tracking == Tracking::Untracked
    }
}

/// The state of a repository and the version of each open file that a list of changes reflects.
pub(super) type ListKey = (PathBuf, Revision, Vec<(FilePath, Option<i32>)>);

impl Git {
    /// Looks up the repository around the file or folder `path` among those already found.
    pub(super) fn known_repo(&self, path: &str) -> Option<&Repo> {
        let known = self.found_in(path.as_ref()).or_else(|| self.found(path));
        known.or_else(|| {
            let contains = |repo: &&Repo| paths::under(path, &FilePath::from(&repo.top));
            self.repos.values().filter(contains).max_by_key(|repo| repo.top.as_os_str().len())
        })
    }

    /// Lists the changed files of the repository around `path` and puts tracked files first.
    ///
    /// An open file is listed by its text and not by the file on disk. It gives none until git has compared the files.
    pub(super) fn changed(&mut self, window: &Window, path: &str) -> Option<Arc<Vec<Changed>>> {
        let repo = self.known_repo(path)?;
        let (top, revision) = (repo.top.clone(), repo.revision);
        let state = Arc::clone(repo.state.as_ref().filter(|state| state.compares)?);
        let within = FilePath::from(&top);
        let docs: Vec<&Doc> =
            window.tabs.docs().filter(|doc| paths::under(doc.path(), &within)).collect();
        for doc in &docs {
            self.update(&window.ctx, doc);
        }
        let version = |doc: &&Doc| {
            let base = self.bases.get(doc.path());
            (doc.path().clone(), base.and_then(|base| base.diffed))
        };
        let list_key = (top.clone(), revision, docs.iter().map(version).collect());
        if let Some((last, files)) = &self.listed
            && *last == list_key
        {
            return Some(Arc::clone(files));
        }
        // The files are in the order of the tree, by their folders and then by their names.
        let mut files: BTreeMap<(bool, String, String), Changed> = BTreeMap::new();
        let mut put = |relative: &str, changed: Changed| {
            let (folder, name) = relative.rsplit_once('/').unwrap_or(("", relative));
            let key = (changed.untracked(), folder.to_owned(), name.to_owned());
            files.insert(key, changed);
        };
        for (relative, diff) in &state.files {
            let path = FilePath::from(top.join(relative));
            let entry = state.entry(relative);
            let tracking = match entry {
                None => Tracking::Untracked,
                Some(entry) if entry.conflicted => Tracking::Conflict,
                Some(_) => Tracking::Tracked,
            };
            let staged = match entry {
                Some(entry) if entry.staged => (!entry.unstaged).then_some(true),
                _ => Some(false),
            };
            let changed =
                Changed { path, tracking, staged, body: diff.body.clone(), gone: diff.gone() };
            put(relative, changed);
        }
        for doc in docs {
            let Some(base) = self.bases.get(doc.path()) else { continue };
            let Some(relative) =
                self.known_repo(doc.path()).and_then(|repo| repo.relative(doc.path()))
            else {
                continue;
            };
            let Some(compared) = &base.compared else { continue };
            let entry = state.entry(&relative);
            let untracked = entry.is_none() && state.untracked.contains(&relative);
            if entry.is_none() && !untracked && base.index().is_none() {
                continue;
            }
            let (folder, name) = relative.rsplit_once('/').unwrap_or(("", &relative));
            let key = (untracked, folder.to_owned(), name.to_owned());
            if compared.chunks.is_empty() {
                // An edit that was undone in the text is still on disk, so the file is listed again once it is saved.
                if doc.dirty() && entry.is_some_and(|entry| !entry.staged) {
                    files.remove(&key);
                }
                continue;
            }
            let staged = match (compared.staged(), compared.chunks.len()) {
                (0, _) => Some(false),
                (staged, all) => (staged == all).then_some(true),
            };
            let file = files.entry(key).or_insert_with(|| Changed {
                path: doc.path().clone(),
                tracking: Tracking::Tracked,
                staged,
                body: Body::Note(""),
                gone: false,
            });
            file.body = Body::Lines(Arc::clone(compared));
            if doc.dirty() && file.tracking == Tracking::Tracked {
                file.staged = staged;
            }
        }
        let files = Arc::new(files.into_values().collect::<Vec<_>>());
        self.listed = Some((list_key, Arc::clone(&files)));
        Some(files)
    }
}
