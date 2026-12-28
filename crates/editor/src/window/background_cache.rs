//! A cache of values that jobs compute off the frame.

use std::collections::HashMap;
use std::hash::Hash;
use std::time::Duration;

use crate::system::Revision;
use crate::system::work::{self, Work};

/// The last value computed for each key.
pub(crate) struct BackgroundCache<K, V> {
    entries: HashMap<K, Entry<V>>,
    /// Counts the changes to the values.
    revision: Revision,
    /// The number of jobs that run, without which there is nothing to poll.
    running: usize,
}

struct Entry<V> {
    value: Option<V>,
    work: Option<Work<V>>,
}

impl<K, V> Default for BackgroundCache<K, V> {
    fn default() -> BackgroundCache<K, V> {
        BackgroundCache { entries: HashMap::new(), revision: Revision::default(), running: 0 }
    }
}

impl<K: Hash + Eq, V: Default + PartialEq + Send + 'static> BackgroundCache<K, V> {
    /// The last value computed for `key`.
    pub(crate) fn get(&self, key: &K) -> Option<&V> {
        self.entries.get(key)?.value.as_ref()
    }

    /// Starts a job that runs `compute` for `key` within `limit`.
    ///
    /// It does nothing while a job for `key` runs, or where `key` has a value and `again` is false.
    pub(crate) fn start(
        &mut self,
        ctx: &egui::Context,
        key: K,
        (again, limit): (bool, Duration),
        compute: impl FnOnce() -> V + Send + 'static,
    ) {
        let entry = self.entries.entry(key).or_insert(Entry { value: None, work: None });
        if entry.work.is_none() && (again || entry.value.is_none()) {
            entry.work = Some(Work::start(ctx, Some(limit), move |job| {
                job.send(compute());
                Ok(())
            }));
            self.running += 1;
        }
    }

    /// Sets the first value of `key` without a job.
    pub(crate) fn settle(&mut self, key: K, value: V) {
        let entry = self.entries.entry(key).or_insert(Entry { value: None, work: None });
        if entry.value.is_none() {
            entry.value = Some(value);
            self.revision.bump();
        }
    }

    /// Stores what the jobs computed, or the default for a job that ended without a value.
    pub(crate) fn poll(&mut self) {
        if self.running == 0 {
            return;
        }
        for entry in self.entries.values_mut() {
            let (values, outcome) = work::poll(&mut entry.work);
            let value = values.into_iter().last().or_else(|| outcome.map(|_| V::default()));
            let Some(value) = value else { continue };
            // A job sends one value, which may arrive before its outcome, so the value ends the job.
            entry.work = None;
            self.running -= 1;
            if entry.value.as_ref() != Some(&value) {
                entry.value = Some(value);
                self.revision.bump();
            }
        }
    }

    /// Lists each key that has a value.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.entries.iter().filter_map(|(key, entry)| Some((key, entry.value.as_ref()?)))
    }

    pub(crate) fn revision(&self) -> Revision {
        self.revision
    }

    /// Whether a job runs.
    #[cfg(test)]
    pub(crate) fn busy(&self) -> bool {
        self.running > 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, mpsc};
    use std::time::Instant;

    #[test]
    fn a_value_polled_before_the_outcome_of_its_job_is_kept() {
        let (ctx, (finish, wait)) = (egui::Context::default(), mpsc::channel::<()>());
        let wait = Mutex::new(wait);
        // The job wakes the frame after it sends and before its outcome, so blocking that wake holds back the outcome.
        ctx.set_request_repaint_callback(move |info| {
            if info.delay.is_zero() {
                _ = wait.lock().unwrap().recv();
            }
        });
        let mut cache = BackgroundCache::default();
        cache.start(&ctx, "a", (false, Duration::from_secs(10)), || 7);
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut poll_until = |done: fn(&BackgroundCache<&str, i32>) -> bool| {
            while !done(&cache) {
                assert!(Instant::now() < deadline, "the job never ended");
                std::thread::sleep(Duration::from_millis(1));
                cache.poll();
            }
            cache.get(&"a").copied()
        };
        assert_eq!(poll_until(|cache| cache.get(&"a").is_some()), Some(7));
        drop(finish);
        assert_eq!(poll_until(|cache| !cache.busy()), Some(7));
    }
}
