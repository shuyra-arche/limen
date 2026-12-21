//! One lane of disjoint half-open ranges. The owner protects
//! the lane and decides when an original record has settled enough to leave.

use crate::utils::{
    identity::treaty::{Entry, GenerationTable, InitializeError, Key, ReserveError, Slot},
    index::{Insertion as TreeInsertion, Link, Tree},
};
use core::cmp::Ordering;
use limen_treaty::model::Range;

/// The coordinates stay fixed from publication through removal.
pub(crate) trait Ranged {
    type Coordinate: Copy + Ord;
    fn range(&self) -> Range<Self::Coordinate>;
}

/// Each prepaid record supplies its own link. The tree stores no copy of
/// the range, role, generation or authority.
pub struct RegionStorage<T, const N: usize> {
    entries: [Entry<T>; N],
    links: [Link; N],
}

impl<T, const N: usize> RegionStorage<T, N> {
    pub const fn new() -> Self {
        Self {
            entries: [const { Entry::EMPTY }; N],
            links: [Link::EMPTY; N],
        }
    }
}

impl<T, const N: usize> Default for RegionStorage<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) struct Lane<Scope, T: 'static> {
    records: GenerationTable<'static, Scope, T>,
    tree: Tree,
}

/// Exact interval and insertion point, valid until the next edit of
/// this tree. Submission consumes the decision under the owner's Turn.
pub(crate) struct Insertion<C> {
    range: Range<C>,
    position: TreeInsertion,
}

impl<C: Copy> Insertion<C> {
    pub(crate) fn range(&self) -> Range<C> {
        self.range
    }
}

fn compare<C: Copy + Ord>(range: Range<C>, existing: Range<C>) -> Ordering {
    if range.end() <= existing.start() {
        Ordering::Less
    } else if range.start() >= existing.end() {
        Ordering::Greater
    } else {
        Ordering::Equal
    }
}

impl<Scope: Copy + Eq, T: Ranged> Lane<Scope, T> {
    pub(crate) fn new<const N: usize>(
        scope: Scope,
        storage: &'static mut RegionStorage<T, N>,
    ) -> Result<Self, InitializeError> {
        Ok(Self {
            records: GenerationTable::new(scope, &mut storage.entries)?,
            tree: Tree::new(&mut storage.links),
        })
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.tree.is_empty()
    }

    pub(crate) fn scope(&self) -> Scope {
        self.records.scope()
    }

    /// Inspect prepaid capacity without reserving a position.
    pub(crate) fn check_reserve(&self, count: usize) -> Result<(), ReserveError> {
        self.records.check_reserve(count)
    }

    /// Valid until the next edit under the same protection as the insertion.
    pub(crate) fn next_key(&self) -> Result<Key<Scope>, ReserveError> {
        self.records.next_key()
    }

    pub(crate) fn advance_empty_scope(&mut self, scope: Scope) -> Result<(), InitializeError>
    where
        Scope: PartialOrd,
    {
        self.records.advance_empty_scope(scope)
    }

    pub(crate) fn get(&self, key: Key<Scope>) -> Option<&T> {
        self.records.get(key)
    }

    /// Follow a link whose owner prevents removal and reuse under this Turn.
    /// External lookups must supply the full key to get or get_mut.
    pub(crate) fn retained_key(&self, slot: Slot) -> Option<Key<Scope>> {
        self.records.published_at(slot.index()).map(|(key, _)| key)
    }

    /// Edits to the original may change its obligations but must never
    /// move its range while it occupies the lane.
    pub(crate) fn get_mut(&mut self, key: Key<Scope>) -> Option<&mut T> {
        self.records.get_mut(key)
    }

    fn indexed(&self, slot: Slot) -> (Key<Scope>, &T) {
        self.records
            .published_at(slot.index())
            .expect("indexed region")
    }

    /// A conflicting range loses before consuming a generation. Adjacent
    /// ranges can be inserted and removed independently.
    pub(crate) fn position(
        &self,
        range: Range<T::Coordinate>,
    ) -> Result<Insertion<T::Coordinate>, ()> {
        let position = self
            .tree
            .prepare(|slot| compare(range, self.indexed(slot).1.range()))?;
        Ok(Insertion { range, position })
    }

    pub(crate) fn conflict(&self, range: Range<T::Coordinate>) -> Option<Range<T::Coordinate>> {
        let slot = self
            .tree
            .find(|slot| compare(range, self.indexed(slot).1.range()))?;
        Some(self.indexed(slot).1.range())
    }

    pub(crate) fn containing(&self, point: T::Coordinate) -> Option<(Key<Scope>, &T)> {
        let slot = self.tree.find(|slot| {
            let range = self.indexed(slot).1.range();
            if point < range.start() {
                Ordering::Less
            } else if point >= range.end() {
                Ordering::Greater
            } else {
                Ordering::Equal
            }
        })?;
        Some(self.indexed(slot))
    }

    fn lower_bound(&self, start: T::Coordinate) -> Option<(Key<Scope>, &T)> {
        let slot = self
            .tree
            .lower_bound(|slot| start.cmp(&self.indexed(slot).1.range().start()))?;
        Some(self.indexed(slot))
    }

    pub(crate) fn first(&self) -> Option<(Key<Scope>, &T)> {
        Some(self.indexed(self.tree.first()?))
    }

    /// Visit one retained record in cyclic address order, optionally
    /// restricted to records inside a fixed window. Disjoint ranges make
    /// the first start in the window conclusive even at the upper edge.
    /// The cursor remains valid after removal and never adds one to an end.
    pub(crate) fn next_after(
        &self,
        cursor: &mut T::Coordinate,
        window: Option<Range<T::Coordinate>>,
    ) -> Option<(Key<Scope>, &T)> {
        let (key, record) = match window {
            None => self.lower_bound(*cursor).or_else(|| self.first())?,
            Some(bounds) => {
                let inside = |from| {
                    self.lower_bound(from)
                        .filter(|(_, record)| bounds.covers(record.range()))
                };
                let start = (*cursor).max(bounds.start());
                inside(start).or_else(|| {
                    if start > bounds.start() {
                        inside(bounds.start())
                    } else {
                        None
                    }
                })?
            }
        };
        *cursor = record.range().end();
        Some((key, record))
    }

    /// The owner checked the next key and the insertion for this exact
    /// range under uninterrupted protection, with no intervening tree edit.
    pub(crate) fn publish(
        &mut self,
        key: Key<Scope>,
        insertion: Insertion<T::Coordinate>,
        record: T,
    ) {
        assert!(insertion.range == record.range(), "preflighted interval");
        self.records.publish_next(key, record);
        self.tree.insert(key.slot(), insertion.position);
    }

    /// The owner has checked settlement. Match the exact generation before
    /// unlinking a slot, and hand the original value back to that owner.
    pub(crate) fn remove(&mut self, key: Key<Scope>) -> T {
        self.records.detach(key).expect("original indexed region");
        self.tree.remove(key.slot());
        let (reclamation, record) = self.records.reclaim(key).expect("detached region");
        assert!(self.records.release(reclamation).is_ok(), "settled region");
        record
    }
}

#[cfg(test)]
#[path = "../tests/lane/mod.rs"]
mod tests;
