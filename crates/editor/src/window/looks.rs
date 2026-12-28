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
            let Some(found) = found.into_iter().last().or_else(|| end.map(|_| V::default())) else {
                continue;
            };
            // A look sends one result, which may arrive before its end, so the result ends the look.
            looking.work = None;
            self.looking -= 1;
            if looking.found.as_ref() != Some(&found) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, mpsc};
    use std::time::Instant;

    #[test]
    fn a_look_polled_between_its_result_and_its_end_keeps_the_result() {
        let (ctx, (end, wait)) = (egui::Context::default(), mpsc::channel::<()>());
        let wait = Mutex::new(wait);
        // The job wakes the frame after it sends and before it ends, so blocking that wake holds back the end.
        ctx.set_request_repaint_callback(move |info| {
            if info.delay.is_zero() {
                _ = wait.lock().unwrap().recv();
            }
        });
        let mut looks = Looks::default();
        looks.start(&ctx, "a", (false, Duration::from_secs(10)), || 7);
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut poll_until = |done: fn(&Looks<&str, i32>) -> bool| {
            while !done(&looks) {
                assert!(Instant::now() < deadline, "the look never ended");
                std::thread::sleep(Duration::from_millis(1));
                looks.poll();
            }
            looks.get(&"a").copied()
        };
        assert_eq!(poll_until(|looks| looks.get(&"a").is_some()), Some(7));
        drop(end);
        assert_eq!(poll_until(|looks| !looks.busy()), Some(7));
    }
}
