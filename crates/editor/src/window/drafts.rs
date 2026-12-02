//! The rows that the open files of the settings define as they are typed, in place of those on disk.

use std::collections::BTreeMap;

use crate::document::Doc;
use crate::filetype::Kind;
use crate::system::Revision;
use crate::system::preferences::{self, Draft};

/// The drafts of a window.
#[derive(Default)]
pub(super) struct Drafts {
    rows: BTreeMap<String, Draft>,
    /// The last version read of each open file.
    versions: BTreeMap<String, i32>,
    revision: Revision,
}

impl Drafts {
    pub(super) fn rows(&self) -> &BTreeMap<String, Draft> {
        &self.rows
    }

    pub(super) fn revision(&self) -> Revision {
        self.revision
    }

    /// Drafts each changed settings file of `docs` that parses and drops the drafts of closed files.
    pub(super) fn read<'a>(&mut self, docs: impl Iterator<Item = &'a Doc>) {
        let mut versions = BTreeMap::new();
        for doc in docs.filter(|doc| matches!(doc.kind(), Some(Kind::Theme | Kind::Language))) {
            let Some(file) = preferences::file_at(doc.path()) else { continue };
            if self.versions.get(file) != Some(&doc.version())
                && let Some(draft) = Draft::read(file, &doc.text().to_string())
                && self.rows.get(file) != Some(&draft)
            {
                self.rows.insert(file.to_string(), draft);
                self.revision.bump();
            }
            versions.insert(file.to_string(), doc.version());
        }
        let count = self.rows.len();
        self.rows.retain(|file, _| versions.contains_key(file));
        if self.rows.len() != count {
            self.revision.bump();
        }
        self.versions = versions;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_theme_is_drafted_as_it_is_typed_and_keeps_its_last_colors_until_it_closes() {
        let path = crate::system::storage::settings().join("themes/nord.json");
        let path = crate::workspace::FilePath::from(&*path);
        let doc = |text: &str| Doc::with_text(std::path::Path::new(""), &path, text).unwrap();
        let (dark, broken) = (doc(r##"{"colors": {"bg": "#000000"}}"##), doc("{\"colors"));
        let mut drafts = Drafts::default();
        drafts.read([&dark].into_iter());
        drafts.read([&dark].into_iter());
        assert_eq!(
            (drafts.rows().len(), drafts.revision().count()),
            (1, 1),
            "one read of one version"
        );
        let row = drafts.rows().clone();
        drafts.read([&broken].into_iter());
        assert_eq!(*drafts.rows(), row);
        drafts.read(std::iter::empty());
        assert!(drafts.rows().is_empty() && drafts.revision().count() == 2);
    }
}
