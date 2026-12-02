//! The store that owns every open document and keeps the histories of closed tabs while the window lasts.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::document::Doc;
use crate::document::doc::ClosedHistory;
use crate::system::Revision;
use crate::workspace::FilePath;

/// The count of closed documents that keep their histories.
const CLOSED_LIMIT: usize = 64;

/// The id of one document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct DocId(u64);

impl Default for DocId {
    /// A new id.
    fn default() -> DocId {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        DocId(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// The open documents, found by their ids and by their paths.
///
/// A path names at most one document, since a file that is open is shown again rather than read a second time.
#[derive(Default)]
pub(crate) struct DocumentStore {
    by_path: HashMap<FilePath, DocId>,
    docs: HashMap<DocId, Doc>,
    /// Counts each document that opens, closes or moves.
    revision: Revision,
    pub(crate) closed: ClosedHistories,
    /// The files that the editor wrote while they were not open.
    pub(crate) written: Vec<FilePath>,

    /// What the last walk read again of the open files.
    pub(crate) reread: Option<crate::document::reload::Reread>,
}

/// The kept histories of closed documents by path.
#[derive(Default)]
pub(crate) struct ClosedHistories {
    histories: VecDeque<(FilePath, ClosedHistory)>,
}

impl DocumentStore {
    /// Keeps `doc` under its id with the history that a closed document at the same path left.
    pub(crate) fn add(&mut self, mut doc: Doc) -> DocId {
        if let Some(closed) = self.closed.take(doc.path()) {
            doc.restore(closed);
        }
        let id = doc.id();
        self.revision.bump();
        self.by_path.insert(doc.path().clone(), id);
        self.docs.insert(id, doc);
        id
    }

    pub(crate) fn get(&self, id: DocId) -> Option<&Doc> {
        self.docs.get(&id)
    }

    pub(crate) fn get_mut(&mut self, id: DocId) -> Option<&mut Doc> {
        self.docs.get_mut(&id)
    }

    /// Identifies the document of `path`.
    pub(crate) fn id(&self, path: &str) -> Option<DocId> {
        self.by_path.get(path).copied()
    }

    /// Removes the document of `id` from the store.
    pub(crate) fn remove(&mut self, id: DocId) -> Option<Doc> {
        let doc = self.docs.remove(&id)?;
        self.revision.bump();
        if self.by_path.get(doc.path()) == Some(&id) {
            self.by_path.remove(doc.path());
        }
        Some(doc)
    }

    /// Files the document of `id` under `path` in place of `old`, ahead of the document's own rename.
    pub(crate) fn repath(&mut self, id: DocId, old: &str, path: &FilePath) {
        if self.by_path.get(old) == Some(&id) {
            self.by_path.remove(old);
        }
        if self.docs.contains_key(&id) {
            self.by_path.insert(path.clone(), id);
            self.revision.bump();
        }
    }

    /// Counts the times that a document opens, closes or moves.
    pub(crate) fn revision(&self) -> Revision {
        self.revision
    }

    /// Each document with its id, in no order.
    pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = (DocId, &mut Doc)> {
        self.docs.iter_mut().map(|(id, doc)| (*id, doc))
    }
}

impl ClosedHistories {
    /// Keeps `history` as the history of `path`, in place of one that it kept before.
    pub(crate) fn keep(&mut self, path: &FilePath, history: ClosedHistory) {
        self.histories.retain(|(closed, _)| closed != path);
        self.histories.push_back((path.clone(), history));
        if self.histories.len() > CLOSED_LIMIT {
            self.histories.pop_front();
        }
    }

    /// Removes and yields the history of `path`.
    pub(crate) fn take(&mut self, path: &str) -> Option<ClosedHistory> {
        let at = self.histories.iter().position(|(closed, _)| closed == path)?;
        self.histories.remove(at).map(|(_, history)| history)
    }

    pub(crate) fn get(&self, path: &str) -> Option<&ClosedHistory> {
        self.histories.iter().find(|(closed, _)| closed == path).map(|(_, history)| history)
    }

    pub(crate) fn get_mut(&mut self, path: &str) -> Option<&mut ClosedHistory> {
        self.histories.iter_mut().find(|(closed, _)| closed == path).map(|(_, history)| history)
    }

    /// Keeps each history of a path under `from` by its new path below `to`.
    ///
    /// A path that went to the Trash keeps the history by the old path.
    pub(crate) fn relocate(&mut self, from: &str, to: Option<&str>) {
        let Some(to) = to else { return };
        for (path, _) in &mut self.histories {
            if let Some(moved) = path.relocated(from, to) {
                *path = moved;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(path: &str) -> Doc {
        Doc::new(path, ropey::Rope::from("a"), None)
    }

    #[test]
    fn a_path_finds_its_newest_document_and_loses_it_only_with_that_document() {
        let mut store = DocumentStore::default();
        let old = store.add(doc("/a.txt"));
        let new = store.add(doc("/a.txt"));
        assert_ne!(old, new);
        assert!(store.remove(old).is_some());
        assert_eq!(store.id("/a.txt"), Some(new));
        assert!(store.remove(new).is_some());
        assert_eq!(store.id("/a.txt"), None);
    }

    #[test]
    fn a_moved_document_is_found_by_its_new_path() {
        let mut store = DocumentStore::default();
        let (first, second) =
            (crate::workspace::untitled_nth(1), crate::workspace::untitled_nth(2));
        let id = store.add(doc(&first));
        store.repath(id, &first, &second);
        assert_eq!((store.id(&first), store.id(&second)), (None, Some(id)));
    }

    #[test]
    fn the_history_closed_longest_ago_goes_past_the_limit() {
        let mut closed = ClosedHistories::default();
        for n in 0..=CLOSED_LIMIT {
            closed.keep(&FilePath::from(format!("/{n}")), ClosedHistory::default());
        }
        closed.keep(&FilePath::from("/1"), ClosedHistory::default());
        assert!(closed.get("/0").is_none());
        closed.keep(&FilePath::from("/x"), ClosedHistory::default());
        assert!(closed.take("/1").is_some() && closed.get("/2").is_none());
    }

    #[test]
    fn a_history_follows_its_file_into_a_moved_folder() {
        let mut closed = ClosedHistories::default();
        closed.keep(&FilePath::from("/a/b.txt"), ClosedHistory::default());
        closed.keep(&FilePath::from("/ab.txt"), ClosedHistory::default());
        closed.relocate("/a", Some("/c"));
        let found = ["/a/b.txt", "/c/b.txt", "/ab.txt"].map(|path| closed.get(path).is_some());
        assert_eq!(found, [false, true, true]);
    }
}
