//! Nest identity and retirement over a single address layer. The owner
//! decides which other layers to check before a publication.

use super::{Error, NestId};
pub(super) use crate::utils::index::space::RegionStorage;
use crate::utils::{
    identity::treaty::{Key, ReserveError},
    index::space::{Insertion, Ranged, Space},
};
use limen_treaty::model::{NestAddress, NestRange};

/// One Nest generation owns every live range in this layer. The inner
/// keys never leave it. Keeping the owner at the layer also lets a retired
/// Nest return storage without resetting the underlying slot generations.
pub(super) struct Regions<T: 'static> {
    space: Space<(), T>,
    owner: Option<NestId>,
    retirement_after: NestAddress,
}

impl<T: Ranged<Coordinate = NestAddress>> Regions<T> {
    pub(super) fn new<const N: usize>(
        storage: &'static mut RegionStorage<T, N>,
    ) -> Result<Self, Error> {
        Ok(Self {
            space: Space::new((), storage).map_err(|_| Error::Capacity)?,
            owner: None,
            retirement_after: NestAddress::new(0),
        })
    }

    fn key(&self, key: Key<()>) -> Key<NestId> {
        Key::new(
            self.owner.expect("occupied layer"),
            key.slot(),
            key.generation(),
        )
    }

    fn local(&self, id: Key<NestId>) -> Result<Key<()>, Error> {
        if self.owner != Some(id.scope()) {
            return Err(Error::Gone);
        }
        Ok(Key::new((), id.slot(), id.generation()))
    }

    pub(super) fn is_empty(&self) -> bool {
        self.space.is_empty()
    }

    pub(super) fn capacity(&self) -> usize {
        self.space.records().capacity()
    }

    pub(super) fn published_at(&self, index: usize) -> Option<(Key<NestId>, &T)> {
        self.space
            .records()
            .published_at(index)
            .map(|(key, record)| (self.key(key), record))
    }

    pub(super) fn position(&self, range: NestRange) -> Result<Insertion<NestAddress>, Error> {
        self.space.position(range).map_err(|_| Error::Conflict)
    }

    pub(super) fn conflict(&self, range: NestRange) -> Option<NestRange> {
        self.space.conflict(range)
    }

    pub(super) fn covering(&self, address: NestAddress) -> Option<(Key<NestId>, &T)> {
        self.space
            .containing(address)
            .map(|(key, record)| (self.key(key), record))
    }

    pub(super) fn at_or_after(&self, start: NestAddress) -> Option<(Key<NestId>, &T)> {
        self.space
            .lower_bound(start)
            .map(|(key, record)| (self.key(key), record))
    }

    /// Visit one original record per step. A blocked retirement cannot
    /// starve its successors, even if the tree rotates between steps.
    pub(super) fn next_region(&mut self) -> Option<(Key<NestId>, &T)> {
        let (key, record) = self
            .space
            .lower_bound(self.retirement_after)
            .or_else(|| self.space.first())?;
        self.retirement_after = record.range().end();
        Some((self.key(key), record))
    }

    pub(super) fn next_key(&self, nest: NestId) -> Result<Key<NestId>, Error> {
        if self.owner.is_some_and(|owner| owner != nest) {
            return Err(Error::Scope);
        }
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

    pub(super) fn get(&self, id: Key<NestId>) -> Result<&T, Error> {
        self.space.records().get(self.local(id)?).ok_or(Error::Gone)
    }

    pub(super) fn get_mut(&mut self, id: Key<NestId>) -> Result<&mut T, Error> {
        self.space.get_mut(self.local(id)?).ok_or(Error::Gone)
    }

    pub(super) fn insert(&mut self, id: Key<NestId>, position: Insertion<NestAddress>, record: T) {
        assert_eq!(*self.owner.get_or_insert(id.scope()), id.scope());
        self.space
            .publish(self.local(id).expect("original Nest"), position, record)
    }

    /// Only the last removal releases the layer to a successor Nest.
    pub(super) fn remove(&mut self, id: Key<NestId>) {
        self.space.remove(self.local(id).expect("original Nest"));
        if self.space.is_empty() {
            self.owner = None;
        }
    }
}
