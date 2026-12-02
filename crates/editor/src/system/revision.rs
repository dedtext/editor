//! The counts of the changes to a source, and the values of a source that a reader last saw.

/// A count of the changes to a source.
///
/// It never goes back, so a sum of revisions changes whenever one of its parts does, as long as no part leaves the sum.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Revision(u64);

impl Revision {
    /// Counts one more change.
    pub fn bump(&mut self) {
        self.0 += 1;
    }

    #[cfg(test)]
    pub fn count(self) -> u64 {
        self.0
    }
}

impl std::ops::Add for Revision {
    type Output = Revision;
    fn add(self, other: Revision) -> Revision {
        Revision(self.0 + other.0)
    }
}

/// The value of a source that a reader last saw.
#[derive(Debug)]
pub struct Seen<T>(Option<T>);

impl<T> Default for Seen<T> {
    fn default() -> Seen<T> {
        Seen(None)
    }
}

impl<T: PartialEq> Seen<T> {
    /// Keeps `now` and says whether it differs from the value kept before, or no value was kept.
    pub fn changed(&mut self, now: T) -> bool {
        if self.0.as_ref() == Some(&now) {
            return false;
        }
        self.0 = Some(now);
        true
    }

    /// Drops the value kept, so that the next look sees a change.
    pub fn forget(&mut self) {
        self.0 = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_changes_at_the_first_look_and_whenever_it_differs_or_was_forgotten() {
        let mut seen = Seen::default();
        assert!(seen.changed(Revision::default()));
        assert!(!seen.changed(Revision::default()));
        let mut revision = Revision::default();
        revision.bump();
        assert!(seen.changed(revision) && !seen.changed(revision));
        seen.forget();
        assert!(seen.changed(revision));
    }

    #[test]
    fn a_sum_of_revisions_changes_whenever_one_of_them_does() {
        let mut parts = [Revision::default(); 2];
        let before = parts[0] + parts[1];
        parts[1].bump();
        assert_ne!(parts[0] + parts[1], before);
    }
}
