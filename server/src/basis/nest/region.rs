//! One non-overlapping layer in a Nest. The owner decides which other
//! layers to check and when its original record can be released.

use super::{Error, NestId};
use crate::utils::{
    identity::treaty::{Entry, GenerationTable, Key, ReserveError, Slot},
    index::{Insertion, Link, Tree},
};
use core::{cmp::Ordering, ptr};
use limen_treaty::model::{NestAddress, NestRange};

pub(super) trait Region {
    fn key(&self) -> Key<NestId>;
    fn range(&self) -> NestRange;
}

pub(super) struct RegionStorage<T, const N: usize> {
    entries: [Entry<T>; N],
    links: [Link; N],
}

impl<T, const N: usize> RegionStorage<T, N> {
    pub(super) const fn new() -> Self {
        Self {
            entries: [const { Entry::EMPTY }; N],
            links: [Link::EMPTY; N],
        }
    }
}

pub(super) struct Regions<T: 'static> {
    entries: GenerationTable<'static, usize, T>,
    tree: Tree,
    retirement_after: NestAddress,
}

/// For an insertion or a conflict query, equality means an intersection
/// of half-open ranges. Adjacent records can retire independently.
fn compare(range: NestRange, existing: NestRange) -> Ordering {
    if range.end() <= existing.start() {
        Ordering::Less
    } else if range.start() >= existing.end() {
        Ordering::Greater
    } else {
        Ordering::Equal
    }
}

impl<T: Region> Regions<T> {
    pub(super) fn new<const N: usize>(
        storage: &'static mut RegionStorage<T, N>,
    ) -> Result<Self, Error> {
        let scope = ptr::from_ref(storage).addr();
        Ok(Self {
            entries: GenerationTable::new(scope, &mut storage.entries)
                .map_err(|_| Error::Capacity)?,
            tree: Tree::new(&mut storage.links),
            retirement_after: NestAddress::new(0),
        })
    }

    pub(super) fn is_empty(&self) -> bool {
        self.tree.is_empty()
    }

    pub(super) fn capacity(&self) -> usize {
        self.entries.capacity()
    }

    pub(super) fn published_at(&self, index: usize) -> Option<&T> {
        self.entries.published_at(index).map(|(_, record)| record)
    }

    fn indexed(&self, slot: Slot) -> &T {
        self.published_at(slot.index()).expect("indexed region")
    }

    pub(super) fn position(&self, range: NestRange) -> Result<Insertion, Error> {
        self.tree
            .prepare(|slot| compare(range, self.indexed(slot).range()))
            .map_err(|_| Error::Conflict)
    }

    pub(super) fn conflict(&self, range: NestRange) -> Option<NestRange> {
        let slot = self
            .tree
            .find(|slot| compare(range, self.indexed(slot).range()))?;
        Some(self.indexed(slot).range())
    }

    pub(super) fn containing(&self, address: NestAddress) -> Option<&T> {
        let slot = self.tree.find(|slot| {
            let range = self.indexed(slot).range();
            if address < range.start() {
                Ordering::Less
            } else if address >= range.end() {
                Ordering::Greater
            } else {
                Ordering::Equal
            }
        })?;
        Some(self.indexed(slot))
    }

    fn lower_bound(&self, start: NestAddress) -> Option<Slot> {
        self.tree
            .lower_bound(|slot| start.cmp(&self.indexed(slot).range().start()))
    }

    pub(super) fn at_or_after(&self, start: NestAddress) -> Option<&T> {
        Some(self.indexed(self.lower_bound(start)?))
    }

    /// Visit one original record per step. A blocked retirement cannot
    /// starve its successors, even if the tree rotates between steps.
    pub(super) fn next_retirement(&mut self) -> Option<&T> {
        let slot = self
            .lower_bound(self.retirement_after)
            .or_else(|| self.tree.first())?;
        let (_, record) = self
            .entries
            .published_at(slot.index())
            .expect("indexed region");
        self.retirement_after = record.range().end();
        Some(record)
    }

    pub(super) fn next_key(&self, nest: NestId) -> Result<Key<NestId>, Error> {
        let key = self.entries.next_key().map_err(|error| match error {
            ReserveError::IdentityExhausted => Error::Exhausted,
            _ => Error::Capacity,
        })?;
        Ok(Key::new(nest, key.slot(), key.generation()))
    }

    // The table has stable storage across Nest generations. Check the
    // complete Nest identity as well as the original slot and generation.
    fn local(&self, id: Key<NestId>) -> Key<usize> {
        Key::new(self.entries.scope(), id.slot(), id.generation())
    }

    pub(super) fn original(&self, id: Key<NestId>) -> Result<&T, Error> {
        self.entries
            .get(self.local(id))
            .filter(|r| r.key() == id)
            .ok_or(Error::Gone)
    }

    pub(super) fn original_mut(&mut self, id: Key<NestId>) -> Result<&mut T, Error> {
        let key = self.local(id);
        self.entries
            .get_mut(key)
            .filter(|r| r.key() == id)
            .ok_or(Error::Gone)
    }

    pub(super) fn publish(&mut self, position: Insertion, record: T) {
        let key = self.local(record.key());
        let reservation = self.entries.reserve().expect("preflighted region");
        assert_eq!(reservation.key(), key);
        assert!(self.entries.publish(reservation, record).is_ok());
        self.tree.insert(key.slot(), position);
    }

    /// The owner checked the exact original and settled its obligations
    /// under the same uninterrupted Nest Turn.
    pub(super) fn remove(&mut self, id: Key<NestId>) {
        let key = self.local(id);
        self.tree.remove(key.slot());
        self.entries.detach(key).expect("original indexed region");
        let (reclamation, _) = self.entries.reclaim(key).expect("detached region");
        self.entries.release(reclamation).expect("settled region");
    }
}
