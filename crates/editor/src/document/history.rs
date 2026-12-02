//! The undo and redo of a document or of the workspace.

/// The count of transactions that a history keeps for undo.
const LIMIT: usize = 500;

/// An edit of a `T`, such as a splice of a text.
pub trait Edit<T>: Sized {
    /// Applies the edit to `target` and gives the edit that undoes it.
    fn apply(self, target: &mut T) -> Result<Self, Self>;
}

/// An id that the transactions of several histories share when one change spans them, such as a rename across files.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TransactionId(pub u64);

/// One step of a history.
#[derive(Clone)]
pub struct Transaction<E, S> {
    /// The edits that undo or redo the change in the order that they apply.
    pub(crate) edits: Vec<E>,
    /// The selection of the view before the change.
    pub(crate) before: S,
    /// The selection of the view after the change.
    pub(crate) after: S,
    pub(crate) id: Option<TransactionId>,
}

/// The transactions that an undo and a redo take back, newest last.
#[derive(Clone)]
pub struct History<E, S> {
    undo: Vec<Transaction<E, S>>,
    redo: Vec<Transaction<E, S>>,
}

impl<E, S> Default for History<E, S> {
    fn default() -> Self {
        History { undo: Vec::new(), redo: Vec::new() }
    }
}

impl<E, S: Clone> History<E, S> {
    /// Records a change as the newest transaction and clears the redos.
    ///
    /// The `edits` lead back to the target as it was before the change, in the order that they apply. The `before`
    /// selection is the view's as the change began.
    pub fn record(&mut self, edits: Vec<E>, before: S, id: Option<TransactionId>) {
        let after = before.clone();
        self.undo.push(Transaction { edits, before, after, id });
        if self.undo.len() > LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Labels the newest transaction with `id`.
    pub fn join(&mut self, id: TransactionId) {
        if let Some(transaction) = self.undo.last_mut() {
            transaction.id = Some(id);
        }
    }

    /// Picks the transaction of `id` that an undo would take back, whether or not it is the newest.
    pub fn find(&self, id: TransactionId) -> Option<&Transaction<E, S>> {
        self.undo.iter().rfind(|t| t.id == Some(id))
    }

    /// Keeps only the edits of the transaction of `id` that `keep` is true of, and drops it where none is left.
    pub fn retain(&mut self, id: TransactionId, keep: impl FnMut(&E) -> bool) {
        let Some(at) = self.undo.iter().rposition(|t| t.id == Some(id)) else { return };
        self.undo[at].edits.retain(keep);
        if self.undo[at].edits.is_empty() {
            self.undo.remove(at);
        }
    }

    /// Undoes the newest transaction in `target`, or redoes one where `redo` is set.
    ///
    /// The view's `selection` as it is now becomes the selection that the next step restores. It gives the selection
    /// to restore, none where there is nothing to step or an edit could not apply, as [`History::settle`] says.
    pub fn step<T>(&mut self, redo: bool, target: &mut T, selection: S) -> Option<S>
    where
        E: Edit<T>,
    {
        let (transaction, at, edits) = self.take(redo, None)?;
        self.settle(transaction, at, apply_all(edits, target), selection, redo)
    }

    /// Takes out the transaction that the next undo or redo would apply.
    ///
    /// The transaction is the newest, or else the one of `id` even when newer ones follow. The result gives the
    /// transaction, its place in the stack and its edits apart. [`History::settle`] then puts the transaction back.
    pub fn take(
        &mut self,
        redo: bool,
        id: Option<TransactionId>,
    ) -> Option<(Transaction<E, S>, usize, Vec<E>)> {
        let stack = if redo { &mut self.redo } else { &mut self.undo };
        let at = match id {
            Some(id) => stack.iter().rposition(|t| t.id == Some(id))?,
            None => stack.len().checked_sub(1)?,
        };
        let mut transaction = stack.remove(at);
        let edits = std::mem::take(&mut transaction.edits);
        Some((transaction, at, edits))
    }

    /// Puts back `transaction`.
    ///
    /// The view's `selection` as it is now becomes the selection that the next step restores. It gives the
    /// selection to restore, none where an edit could not apply.
    ///
    /// Each stack keeps the edits that it would apply:
    ///
    ///   - where every edit applied, the transaction goes on the other stack;
    ///   - where none did, the transaction goes back to `at` unchanged;
    ///   - where some stayed applied, they go on the other stack and the rest go back to `at`.
    pub fn settle(
        &mut self,
        mut transaction: Transaction<E, S>,
        at: usize,
        applied: Applied<E>,
        selection: S,
        redo: bool,
    ) -> Option<S> {
        let (from, to) =
            if redo { (&mut self.redo, &mut self.undo) } else { (&mut self.undo, &mut self.redo) };
        let (back, rest) = match applied {
            Applied::Whole(back) => (back, Vec::new()),
            Applied::Unapplied(rest) => (Vec::new(), rest),
            Applied::Part { back, rest } => (back, rest),
        };
        let whole = rest.is_empty();
        if !rest.is_empty() {
            let (before, after) = (transaction.before.clone(), transaction.after.clone());
            let id = transaction.id;
            from.insert(at.min(from.len()), Transaction { edits: rest, before, after, id });
        }
        if back.is_empty() && !whole {
            return None;
        }
        transaction.edits = back;
        let restored = match redo {
            true => {
                transaction.before = selection;
                transaction.after.clone()
            }
            false => {
                transaction.after = selection;
                transaction.before.clone()
            }
        };
        to.push(transaction);
        whole.then_some(restored)
    }

    /// Puts back the transaction `taken` under the `newer` ones.
    ///
    /// The history becomes what it would be had the step ended before they were recorded. Each of them cleared what a
    /// redo would take back, so the step stays only where it goes on the stack of undo.
    pub fn settle_under(
        &mut self,
        newer: usize,
        taken: (Transaction<E, S>, usize),
        applied: Applied<E>,
        selection: S,
        redo: bool,
    ) -> Option<S> {
        let recorded = self.undo.split_off(self.undo.len().saturating_sub(newer));
        let (transaction, at) = taken;
        let restored = self.settle(transaction, at, applied, selection, redo);
        if !recorded.is_empty() {
            self.undo.extend(recorded);
            let excess = self.undo.len().saturating_sub(LIMIT);
            self.undo.drain(..excess);
            self.redo.clear();
        }
        restored
    }

    /// Every edit that an undo or a redo would apply, such as for a change of the target that they apply to.
    pub fn edits_mut(&mut self) -> impl Iterator<Item = &mut E> {
        self.undo.iter_mut().chain(&mut self.redo).flat_map(|t| &mut t.edits)
    }

    /// Every selection that an undo or a redo would restore.
    pub fn selections_mut(&mut self) -> impl Iterator<Item = &mut S> {
        let transactions = self.undo.iter_mut().chain(&mut self.redo);
        transactions.flat_map(|t| [&mut t.before, &mut t.after])
    }

    /// The transaction that an undo would take back.
    pub fn next_undo(&self) -> Option<&Transaction<E, S>> {
        self.undo.last()
    }

    /// The transaction that a redo would make again.
    pub fn next_redo(&self) -> Option<&Transaction<E, S>> {
        self.redo.last()
    }
}

/// The result of applying the edits of a transaction.
pub enum Applied<E> {
    /// Every edit applied, and these lead back.
    Whole(Vec<E>),
    /// An edit failed and the earlier ones were taken back.
    Unapplied(Vec<E>),
    /// An edit failed and some before it could not be taken back.
    ///
    /// `back` leads back over the edits that stayed applied, and `rest` lists those that did not apply.
    Part { back: Vec<E>, rest: Vec<E> },
}

/// Applies `edits` to `target` in order, and takes back those that applied where a later one fails.
pub fn apply_all<T, E: Edit<T>>(edits: Vec<E>, target: &mut T) -> Applied<E> {
    let mut back = Vec::new();
    let mut edits = edits.into_iter();
    while let Some(edit) = edits.next() {
        let failed = match edit.apply(target) {
            Ok(edit) => {
                back.push(edit);
                continue;
            }
            Err(failed) => failed,
        };
        let mut rest: Vec<E> = std::iter::once(failed).chain(edits).collect();
        while let Some(edit) = back.pop() {
            match edit.apply(target) {
                Ok(again) => rest.insert(0, again),
                Err(edit) => {
                    back.push(edit);
                    back.reverse();
                    return Applied::Part { back, rest };
                }
            }
        }
        return Applied::Unapplied(rest);
    }
    back.reverse();
    Applied::Whole(back)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An edit of a list of numbers that pushes one or pops the last.
    enum Push {
        Push(u32),
        Pop,
    }

    impl Edit<Vec<u32>> for Push {
        fn apply(self, target: &mut Vec<u32>) -> Result<Push, Push> {
            match self {
                // A list refuses a number that it already has, which stands for an edit that fails.
                Push::Push(n) if target.contains(&n) => Err(Push::Push(n)),
                Push::Push(n) => {
                    target.push(n);
                    Ok(Push::Pop)
                }
                Push::Pop => target.pop().map(Push::Push).ok_or(Push::Pop),
            }
        }
    }

    #[test]
    fn undo_restores_the_selection_before_a_transaction_and_redo_the_one_after() {
        let (mut list, mut history) = (vec![1], History::default());
        list.extend([2, 3]);
        history.record(vec![Push::Pop, Push::Pop], 'a', Some(TransactionId(7)));
        assert_eq!(history.next_undo().and_then(|t| t.id), Some(TransactionId(7)));
        assert_eq!(history.step(false, &mut list, 'b'), Some('a'));
        assert_eq!(list, [1]);
        assert_eq!(history.step(false, &mut list, 'c'), None);
        assert_eq!(history.step(true, &mut list, 'a'), Some('b'));
        assert_eq!(list, [1, 2, 3]);
        assert_eq!(history.step(false, &mut list, 'b'), Some('a'));
        assert_eq!(list, [1]);
    }

    #[test]
    fn a_new_transaction_clears_the_redo_and_the_oldest_goes_past_the_limit() {
        let (mut list, mut history) = (Vec::new(), History::default());
        for n in 0..LIMIT as u32 + 1 {
            list.push(n);
            history.record(vec![Push::Pop], n, None);
        }
        while history.step(false, &mut list, 0).is_some() {}
        assert_eq!(list, [0]);
        history.record(vec![Push::Pop], 0, None);
        assert!(history.next_redo().is_none());
    }

    #[test]
    fn a_transaction_of_an_id_is_undone_under_newer_ones_and_keeps_only_the_edits_left() {
        let (mut list, mut history) = (vec![1, 2, 3], History::default());
        history.record(vec![Push::Pop, Push::Pop], 'a', Some(TransactionId(1)));
        list.push(4);
        history.record(vec![Push::Pop], 'b', None);
        history.retain(TransactionId(1), {
            let mut first = true;
            move |_| std::mem::take(&mut first)
        });
        assert_eq!(history.find(TransactionId(1)).map(|t| t.edits.len()), Some(1));
        let (transaction, at, edits) = history.take(false, Some(TransactionId(1))).unwrap();
        let applied = apply_all(edits, &mut list);
        assert_eq!(history.settle(transaction, at, applied, 'c', false), Some('a'));
        assert_eq!(list, [1, 2, 3]);
        assert_eq!(history.next_undo().map(|t| &t.before), Some(&'b'));
    }

    #[test]
    fn an_undo_that_fails_partway_takes_back_its_edits_and_stays_to_undo() {
        let (mut list, mut history) = (vec![1, 2], History::default());
        history.record(vec![Push::Push(3), Push::Push(1)], 'a', None);
        assert_eq!(history.step(false, &mut list, 'b'), None);
        assert_eq!(list, [1, 2]);
        assert!(history.next_redo().is_none());
        assert_eq!(history.next_undo().map(|t| t.edits.len()), Some(2));
    }

    #[test]
    fn an_undo_whose_take_back_fails_too_splits_between_undo_and_redo() {
        let (mut list, mut history) = (vec![3, 3], History::default());
        // The push fails, and so does the push that would take back the pop, since the list has a 3 left.
        history.record(vec![Push::Pop, Push::Push(3)], 'a', None);
        assert_eq!(history.step(false, &mut list, 'b'), None);
        assert_eq!(list, [3]);
        assert_eq!(history.next_undo().map(|t| t.edits.len()), Some(1));
        assert_eq!(history.next_redo().map(|t| t.edits.len()), Some(1));
    }
}
