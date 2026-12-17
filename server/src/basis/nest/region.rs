//! Nest identity and retirement over a single address layer. The owner
//! decides which other layers to check before a publication.

use super::{Error, NestId};
pub(super) use crate::utils::index::space::RegionStorage;
use crate::utils::{
    identity::treaty::{Key, ReserveError},
    index::{
        Insertion,
        space::{Ranged, Space},
    },
};
use core::ptr;
use limen_treaty::model::{NestAddress, NestRange};

pub(super) trait Region: Ranged<Coordinate = NestAddress> {
    fn key(&self) -> Key<NestId>;
}

pub(super) struct Regions<T: 'static> {
    space: Space<usize, T>,
    retirement_after: NestAddress,
}

impl<T: Region> Regions<T> {
    pub(super) fn new<const N: usize>(
        storage: &'static mut RegionStorage<T, N>,
    ) -> Result<Self, Error> {
        let scope = ptr::from_ref(storage).addr();
        Ok(Self {
            space: Space::new(scope, storage).map_err(|_| Error::Capacity)?,
            retirement_after: NestAddress::new(0),
        })
    }

    pub(super) fn is_empty(&self) -> bool {
        self.space.is_empty()
    }

    pub(super) fn capacity(&self) -> usize {
        self.space.records().capacity()
    }

    pub(super) fn published_at(&self, index: usize) -> Option<&T> {
        self.space
            .records()
            .published_at(index)
            .map(|(_, record)| record)
    }

    pub(super) fn position(&self, range: NestRange) -> Result<Insertion, Error> {
        self.space.position(range).map_err(|_| Error::Conflict)
    }

    pub(super) fn conflict(&self, range: NestRange) -> Option<NestRange> {
        self.space.conflict(range)
    }

    pub(super) fn containing(&self, address: NestAddress) -> Option<&T> {
        self.space.containing(address).map(|(_, record)| record)
    }

    pub(super) fn at_or_after(&self, start: NestAddress) -> Option<&T> {
        self.space.lower_bound(start).map(|(_, record)| record)
    }

    /// Visit one original record per step. A blocked retirement cannot
    /// starve its successors, even if the tree rotates between steps.
    pub(super) fn next_retirement(&mut self) -> Option<&T> {
        let (_, record) = self
            .space
            .lower_bound(self.retirement_after)
            .or_else(|| self.space.first())?;
        self.retirement_after = record.range().end();
        Some(record)
    }

    pub(super) fn next_key(&self, nest: NestId) -> Result<Key<NestId>, Error> {
        let key = self
            .space
            .records()
            .next_key()
            .map_err(|error| match error {
                ReserveError::IdentityExhausted => Error::Exhausted,
                _ => Error::Capacity,
            })?;
        Ok(Key::new(nest, key.slot(), key.generation()))
    }

    // The table has stable storage across Nest generations. Check the
    // complete Nest identity as well as the original slot and generation.
    fn local(&self, id: Key<NestId>) -> Key<usize> {
        Key::new(self.space.records().scope(), id.slot(), id.generation())
    }

    pub(super) fn original(&self, id: Key<NestId>) -> Result<&T, Error> {
        self.space
            .records()
            .get(self.local(id))
            .filter(|r| r.key() == id)
            .ok_or(Error::Gone)
    }

    pub(super) fn original_mut(&mut self, id: Key<NestId>) -> Result<&mut T, Error> {
        let key = self.local(id);
        self.space
            .get_mut(key)
            .filter(|r| r.key() == id)
            .ok_or(Error::Gone)
    }

    pub(super) fn publish(&mut self, position: Insertion, record: T) {
        self.space
            .publish(self.local(record.key()), position, record)
    }

    /// The owner checked the exact original and settled its obligations
    /// under the same uninterrupted Nest Turn.
    pub(super) fn remove(&mut self, id: Key<NestId>) {
        self.space.remove(self.local(id));
    }
}
