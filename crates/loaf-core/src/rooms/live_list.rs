//! A list's rows now and each change to them.

use alloc::boxed::Box;
use core::hash::Hash;
use core::pin::Pin;
use std::collections::HashSet;

use eyeball_im::{ObservableVector, VectorDiff};
use futures_util::{Stream, StreamExt as _, stream};

/// A list that stays current: its rows now, and each batch of changes.
pub struct LiveList<T> {
    /// The rows after every batch [`Self::next`] has returned.
    rows: Vec<T>,
    /// The batches still to come.
    diffs: Pin<Box<dyn Stream<Item = Vec<VectorDiff<T>>> + Send>>,
}

impl<T: Clone + Send + Sync + 'static> LiveList<T> {
    /// The rows after every batch [`Self::next`] has returned.
    #[must_use]
    pub fn rows(&self) -> &[T] {
        &self.rows
    }

    /// Waits for the next batch, applies it to [`Self::rows`], and returns
    /// it. `None` once the list has ended.
    pub async fn next(&mut self) -> Option<Vec<VectorDiff<T>>> {
        let batch = self.diffs.next().await?;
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
        }
    }

    /// A list with no rows whose [`Self::next`] is `None` at once.
    pub(crate) fn ended() -> Self {
        Self {
            rows: Vec::new(),
            diffs: Box::pin(stream::empty()),
        }
    }
}

impl<T: Clone + Send + Sync + 'static> From<&ObservableVector<T>> for LiveList<T> {
    /// The rows `list` holds now and each batch of changes made to it after,
    /// ending when `list` is dropped.
    fn from(list: &ObservableVector<T>) -> Self {
        let (rows, diffs) = list.subscribe().into_values_and_batched_stream();
        Self {
            rows: rows.into_iter().collect(),
            diffs: Box::pin(diffs),
        }
    }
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
pub(crate) trait Keyed {
    /// The part of a row that stays the same while the rest changes.
    type Key: Eq + Hash + Clone;

    /// This row's key.
    fn key(&self) -> Self::Key;
}

/// Changes `list` into `rows` with inserts, removes and sets that leave
/// kept rows in place, sent as one batch. Every list goes through this, so
/// the apps only ever see inserts, removes and sets.
pub(crate) fn reconcile<T>(list: &mut ObservableVector<T>, rows: Vec<T>)
where
    T: Keyed + Clone + PartialEq + Send + Sync + 'static,
{
    let kept: HashSet<T::Key> = rows.iter().map(Keyed::key).collect();
    let length = rows.len();
    let mut list = list.transaction();

    // Rows whose key is gone, last first so each index still holds.
    for index in (0..list.len()).rev() {
        if list.get(index).is_some_and(|row| !kept.contains(&row.key())) {
            list.remove(index);
        }
    }

    for (index, row) in rows.into_iter().enumerate() {
        let key = row.key();
        match list.get(index) {
            Some(current) if *current == row => {}
            Some(current) if current.key() == key => {
                list.set(index, row);
            }
            _ => {
                let later = list
                    .iter()
                    .enumerate()
                    .skip(index.saturating_add(1))
                    .find(|(_, current)| current.key() == key)
                    .map(|(from, _)| from);
                if let Some(from) = later {
                    list.remove(from);
                }
                list.insert(index, row);
            }
        }
    }

    list.truncate(length);
    list.commit();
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
        let (_, rows) = reconciled(&["a", "b", "a", "a"], &["b", "a", "a2"]);
        assert_eq!(rows, [Row("b"), Row("a"), Row("a2")]);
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
