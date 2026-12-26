//! The looks at a project's files that a window keeps.

use std::collections::HashMap;
use std::hash::Hash;
use std::time::Duration;

use crate::system::Revision;
use crate::system::work::{self, Work};

/// The results of the looks by key.
pub(crate) struct Looks<K, V> {
    found: HashMap<K, Looking<V>>,
    /// Counts the changes to what was found.
    revision: Revision,
    /// The number of looks under way, without which there is nothing to poll.
    looking: usize,
}

struct Looking<V> {
    found: Option<V>,
    work: Option<Work<V>>,
}

impl<K, V> Default for Looks<K, V> {
    fn default() -> Looks<K, V> {
        Looks { found: HashMap::new(), revision: Revision::default(), looking: 0 }
    }
}

impl<K: Hash + Eq, V: Default + PartialEq + Send + 'static> Looks<K, V> {
    /// What the last look at `key` found.
    pub(crate) fn get(&self, key: &K) -> Option<&V> {
        self.found.get(key)?.found.as_ref()
    }

    /// Starts `look` at `key` within `limit` unless one is under way or ended and `again` is false.
    pub(crate) fn start(
        &mut self,
        ctx: &egui::Context,
        key: K,
        (again, limit): (bool, Duration),
        look: impl FnOnce() -> V + Send + 'static,
    ) {
        let looking = self.found.entry(key).or_insert(Looking { found: None, work: None });
        if looking.work.is_none() && (again || looking.found.is_none()) {
            looking.work = Some(Work::start(ctx, Some(limit), move |job| {
                job.send(look());
                Ok(())
            }));
            self.looking += 1;
        }
    }

    /// Keeps `value` for `key` without a look.
    pub(crate) fn settle(&mut self, key: K, value: V) {
        let looking = self.found.entry(key).or_insert(Looking { found: None, work: None });
        if looking.found.is_none() {
            looking.found = Some(value);
            self.revision.bump();
        }
    }

    /// Polls the looks under way for what they found.
    pub(crate) fn poll(&mut self) {
        if self.looking == 0 {
            return;
        }
        for looking in self.found.values_mut() {
            let (found, end) = work::poll(&mut looking.work);
            self.looking -= usize::from(end.is_some());
            let found = found.into_iter().last().or_else(|| end.map(|_| V::default()));
            if let Some(found) = found.filter(|found| looking.found.as_ref() != Some(found)) {
                looking.found = Some(found);
                self.revision.bump();
            }
        }
    }

    /// Lists each key with what its last look found.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.found.iter().filter_map(|(key, looking)| Some((key, looking.found.as_ref()?)))
    }

    pub(crate) fn revision(&self) -> Revision {
        self.revision
    }

    /// Whether a look is under way.
    #[cfg(test)]
    pub(crate) fn busy(&self) -> bool {
        self.looking > 0
    }
}
