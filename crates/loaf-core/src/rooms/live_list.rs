//! A list's rows now and each change to them.

use alloc::boxed::Box;
use core::hash::Hash;
use core::pin::Pin;
use std::collections::{HashMap, HashSet};

use eyeball_im::{ObservableVector, ObservableVectorTransaction, VectorDiff};
use futures_util::{Stream, StreamExt as _, stream};

/// A list that stays current: its rows now, and each batch of changes.
pub struct LiveList<T> {
    /// The rows after every batch [`Self::next`] has returned.
    rows: Vec<T>,
    /// The batches still to come.
    diffs: Pin<Box<dyn Stream<Item = Vec<VectorDiff<T>>> + Send>>,
    /// Turns a batch the apps aren't sent (a reader that fell behind gets a
    /// `Reset`) into inserts, removes and sets against the rows before it.
    catch_up: CatchUp<T>,
}

/// Turns a batch into inserts, removes and sets against the rows before it.
type CatchUp<T> = fn(&[T], Vec<VectorDiff<T>>) -> Vec<VectorDiff<T>>;

impl<T: Clone + Send + Sync + 'static> LiveList<T> {
    /// The rows after every batch [`Self::next`] has returned.
    #[must_use]
    pub fn rows(&self) -> &[T] {
        &self.rows
    }

    /// Waits for the next batch, applies it to [`Self::rows`], and returns
    /// it as inserts, removes and sets only. `None` once the list has ended.
    pub async fn next(&mut self) -> Option<Vec<VectorDiff<T>>> {
        let batch = (self.catch_up)(&self.rows, self.diffs.next().await?);
        for diff in batch.iter().cloned() {
            apply(&mut self.rows, diff);
        }
        Some(batch)
    }

    /// The same list, holding `guard` until it is dropped: the work that
    /// keeps the list current stops when nobody holds the list any more.
    pub(crate) fn holding(self, guard: impl Send + 'static) -> Self {
        Self {
            rows: self.rows,
            diffs: Box::pin(self.diffs.map(move |batch| {
                let _held = &guard;
                batch
            })),
            catch_up: self.catch_up,
        }
    }

    /// A list with no rows whose [`Self::next`] is `None` at once.
    pub(crate) fn ended() -> Self {
        Self {
            rows: Vec::new(),
            diffs: Box::pin(stream::empty()),
            catch_up: |_, batch| batch,
        }
    }
}

impl<T> From<&ObservableVector<T>> for LiveList<T>
where
    T: Keyed + Clone + PartialEq + Send + Sync + 'static,
{
    /// The rows `list` holds now and each batch of changes made to it after,
    /// ending when `list` is dropped.
    fn from(list: &ObservableVector<T>) -> Self {
        let (rows, diffs) = list.subscribe().into_values_and_batched_stream();
        Self {
            rows: rows.into_iter().collect(),
            diffs: Box::pin(diffs),
            catch_up,
        }
    }
}

/// `batch` as inserts, removes and sets against `rows`: as it is when it
/// holds only those, and otherwise the changes [`changes_between`] finds
/// from `rows` to the rows the batch leads to.
fn catch_up<T>(rows: &[T], batch: Vec<VectorDiff<T>>) -> Vec<VectorDiff<T>>
where
    T: Keyed + Clone + PartialEq,
{
    if batch.iter().all(is_insert_remove_or_set) {
        return batch;
    }
    let mut target = rows.to_vec();
    for diff in batch {
        apply(&mut target, diff);
    }
    changes_between(rows, target)
        .into_iter()
        .map(VectorDiff::from)
        .collect()
}

/// Whether `diff` is one of the three kinds the apps are sent.
const fn is_insert_remove_or_set<T>(diff: &VectorDiff<T>) -> bool {
    matches!(
        diff,
        VectorDiff::Insert { index: _, value: _ }
            | VectorDiff::Remove { index: _ }
            | VectorDiff::Set { index: _, value: _ }
    )
}

/// Applies `diff` to `rows`. An index past the end changes nothing: the
/// diffs come from an `ObservableVector`, whose indices are always in range.
fn apply<T>(rows: &mut Vec<T>, diff: VectorDiff<T>)
where
    T: Clone,
{
    match diff {
        VectorDiff::Append { values } => rows.extend(values),
        VectorDiff::Clear => rows.clear(),
        VectorDiff::PushFront { value } => rows.insert(0, value),
        VectorDiff::PushBack { value } => rows.push(value),
        VectorDiff::PopFront => {
            if !rows.is_empty() {
                rows.remove(0);
            }
        }
        VectorDiff::PopBack => {
            rows.pop();
        }
        VectorDiff::Insert { index, value } => {
            if index <= rows.len() {
                rows.insert(index, value);
            }
        }
        VectorDiff::Set { index, value } => {
            if let Some(row) = rows.get_mut(index) {
                *row = value;
            }
        }
        VectorDiff::Remove { index } => {
            if index < rows.len() {
                rows.remove(index);
            }
        }
        VectorDiff::Truncate { length } => rows.truncate(length),
        VectorDiff::Reset { values } => *rows = values.into_iter().collect(),
    }
}

/// What tells one row from another across a change to the list.
pub trait Keyed {
    /// The part of a row that stays the same while the rest changes.
    type Key: Eq + Hash + Clone;

    /// This row's key.
    fn key(&self) -> Self::Key;
}

/// One change to a list, of the three kinds the apps are sent.
enum Change<T> {
    /// `value` goes in at `index`.
    Insert {
        /// Where it goes.
        index: usize,
        /// The row.
        value: T,
    },
    /// The row at `index` goes.
    Remove {
        /// Where it was.
        index: usize,
    },
    /// The row at `index` becomes `value`.
    Set {
        /// Where it is.
        index: usize,
        /// The row now.
        value: T,
    },
}

impl<T: Clone> From<Change<T>> for VectorDiff<T> {
    fn from(change: Change<T>) -> Self {
        match change {
            Change::Insert { index, value } => Self::Insert { index, value },
            Change::Remove { index } => Self::Remove { index },
            Change::Set { index, value } => Self::Set { index, value },
        }
    }
}

/// The inserts, removes and sets that change `current` into `rows`,
/// leaving kept rows in place: rows whose key is gone are removed, a row
/// whose key stays but whose value changed is set, a row that moved is
/// removed where it was and inserted where it goes, and rows left over at
/// the end are removed, last first. The list is searched for a row only
/// when it holds one of that key further on, so a row that is new costs
/// no search.
fn changes_between<T>(current: &[T], rows: Vec<T>) -> Vec<Change<T>>
where
    T: Keyed + Clone + PartialEq,
{
    let kept: HashSet<T::Key> = rows.iter().map(Keyed::key).collect();
    let length = rows.len();
    let mut list = current.to_vec();
    let mut changes = Vec::new();

    // Rows whose key is gone, last first so each index still holds.
    for index in (0..list.len()).rev() {
        if list.get(index).is_some_and(|row| !kept.contains(&row.key())) {
            list.remove(index);
            changes.push(Change::Remove { index });
        }
    }

    // How many rows of each key the list holds from the index being
    // looked at on.
    let mut ahead: HashMap<T::Key, usize> = HashMap::new();
    for row in &list {
        let count = ahead.entry(row.key()).or_default();
        *count = count.saturating_add(1);
    }

    for (index, row) in rows.into_iter().enumerate() {
        let key = row.key();
        let is_in_place = list.get(index).is_some_and(|current| current.key() == key);
        let is_ahead = ahead.get(&key).is_some_and(|count| *count > 0);
        if is_ahead && let Some(count) = ahead.get_mut(&key) {
            *count = count.saturating_sub(1);
        }
        if is_in_place {
            if let Some(slot) = list.get_mut(index)
                && *slot != row
            {
                slot.clone_from(&row);
                changes.push(Change::Set { index, value: row });
            }
            continue;
        }
        if is_ahead
            && let Some(from) = list
                .iter()
                .enumerate()
                .skip(index.saturating_add(1))
                .find(|(_, current)| current.key() == key)
                .map(|(from, _)| from)
        {
            list.remove(from);
            changes.push(Change::Remove { index: from });
        }
        list.insert(index, row.clone());
        changes.push(Change::Insert { index, value: row });
    }

    // Rows that share a key with an earlier one can be left over.
    while list.len() > length {
        list.pop();
        changes.push(Change::Remove { index: list.len() });
    }
    changes
}

/// Changes `list` into `rows` with the inserts, removes and sets
/// [`changes_between`] finds, sent as one batch. Every list goes through
/// this, so the apps only ever see inserts, removes and sets. A list that
/// already holds `rows` is left alone, and nothing is sent.
pub(crate) fn reconcile<T>(list: &mut ObservableVector<T>, rows: Vec<T>)
where
    T: Keyed + Clone + PartialEq + Send + Sync + 'static,
{
    if list.iter().eq(&rows) {
        return;
    }
    let current: Vec<T> = list.iter().cloned().collect();
    let changes = changes_between(&current, rows);
    let mut list = list.transaction();
    for change in changes {
        change.apply_to(&mut list);
    }
    list.commit();
}

impl<T: Clone + Send + Sync + 'static> Change<T> {
    /// Makes this change to `list`.
    fn apply_to(self, list: &mut ObservableVectorTransaction<'_, T>) {
        match self {
            Self::Insert { index, value } => list.insert(index, value),
            Self::Remove { index } => {
                list.remove(index);
            }
            Self::Set { index, value } => {
                list.set(index, value);
            }
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use alloc::sync::Arc;

    use futures_util::FutureExt as _;

    use super::*;

    /// A row named by its first letter.
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Row(&'static str);

    impl Keyed for Row {
        type Key = Option<char>;

        fn key(&self) -> Option<char> {
            self.0.chars().next()
        }
    }

    /// The diffs `reconcile` sends when a list holding `before` is given
    /// `after`, and the list's rows afterwards.
    fn reconciled(before: &[&'static str], after: &[&'static str]) -> (Vec<VectorDiff<Row>>, Vec<Row>) {
        let mut list = ObservableVector::new();
        list.append(before.iter().copied().map(Row).collect());
        let (_, mut batches) = list.subscribe().into_values_and_batched_stream();
        reconcile(&mut list, after.iter().copied().map(Row).collect());
        let diffs = batches.next().now_or_never().flatten().unwrap_or_default();
        (diffs, list.iter().cloned().collect())
    }

    #[test]
    fn a_new_row_arrives_as_one_insert() {
        let (diffs, rows) = reconciled(&["a", "c"], &["a", "b", "c"]);
        assert_eq!(
            diffs,
            [VectorDiff::Insert {
                index: 1,
                value: Row("b")
            }]
        );
        assert_eq!(rows, [Row("a"), Row("b"), Row("c")]);
    }

    #[test]
    fn a_gone_row_leaves_as_one_remove() {
        let (diffs, rows) = reconciled(&["a", "b", "c"], &["a", "c"]);
        assert_eq!(diffs, [VectorDiff::Remove { index: 1 }]);
        assert_eq!(rows, [Row("a"), Row("c")]);
    }

    #[test]
    fn a_changed_row_is_set_in_place() {
        let (diffs, rows) = reconciled(&["a", "b"], &["a", "b2"]);
        assert_eq!(
            diffs,
            [VectorDiff::Set {
                index: 1,
                value: Row("b2")
            }]
        );
        assert_eq!(rows, [Row("a"), Row("b2")]);
    }

    #[test]
    fn a_moved_row_is_removed_then_inserted() {
        let (diffs, rows) = reconciled(&["a", "b", "c"], &["c", "a", "b"]);
        assert_eq!(
            diffs,
            [
                VectorDiff::Remove { index: 2 },
                VectorDiff::Insert {
                    index: 0,
                    value: Row("c")
                }
            ]
        );
        assert_eq!(rows, [Row("c"), Row("a"), Row("b")]);
    }

    #[test]
    fn equal_rows_yield_no_diff() {
        let (diffs, rows) = reconciled(&["a", "b"], &["a", "b"]);
        assert_eq!(diffs, []);
        assert_eq!(rows, [Row("a"), Row("b")]);
    }

    #[test]
    fn rows_that_share_a_key_end_as_given() {
        let (diffs, rows) = reconciled(&["a", "b", "a", "a"], &["b", "a", "a2"]);
        assert_eq!(rows, [Row("b"), Row("a"), Row("a2")]);
        assert!(diffs.iter().all(is_insert_remove_or_set), "{diffs:?}");
    }

    #[test]
    fn a_reader_that_falls_behind_still_gets_inserts_removes_and_sets() {
        let mut source = ObservableVector::new();
        source.append([Row("a"), Row("z")].into_iter().collect());
        let mut list = LiveList::from(&source);

        // More batches than the subscriber's buffer holds, each its own.
        let letters = [
            "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r", "s", "t", "u",
        ];
        for letter in letters {
            source.push_back(Row(letter));
        }
        source.remove(1);
        let wanted: Vec<Row> = source.iter().cloned().collect();

        while list.rows() != wanted {
            let batch = list.next().now_or_never().flatten().unwrap();
            assert!(batch.iter().all(is_insert_remove_or_set), "{batch:?}");
        }
    }

    #[tokio::test]
    async fn next_applies_the_batch_to_rows() {
        let mut source = ObservableVector::new();
        source.push_back(Row("a"));
        let mut list = LiveList::from(&source);
        assert_eq!(list.rows(), [Row("a")]);

        reconcile(&mut source, vec![Row("b"), Row("a2")]);
        let batch = list.next().await.unwrap();
        assert_eq!(batch.len(), 2);
        assert_eq!(list.rows(), [Row("b"), Row("a2")]);

        drop(source);
        assert!(list.next().await.is_none());
    }

    #[tokio::test]
    async fn every_kind_of_change_is_applied() {
        let mut source = ObservableVector::new();
        let mut list = LiveList::from(&source);
        source.append([Row("a"), Row("b"), Row("c")].into_iter().collect());
        source.push_front(Row("z"));
        source.pop_back();
        source.pop_front();
        source.truncate(1);
        source.push_back(Row("d"));
        list.next().await.unwrap();
        assert_eq!(list.rows(), [Row("a"), Row("d")]);
        source.clear();
        list.next().await.unwrap();
        assert_eq!(list.rows(), []);
    }

    #[tokio::test]
    async fn an_ended_list_is_empty_and_done() {
        let mut list = LiveList::<Row>::ended();
        assert_eq!(list.rows(), []);
        assert!(list.next().await.is_none());
    }

    #[tokio::test]
    async fn a_held_guard_goes_with_the_list() {
        let source = ObservableVector::<Row>::new();
        let guard = Arc::new(());
        let list = LiveList::from(&source).holding(Arc::clone(&guard));
        assert_eq!(Arc::strong_count(&guard), 2);
        drop(list);
        assert_eq!(Arc::strong_count(&guard), 1);
    }
}
