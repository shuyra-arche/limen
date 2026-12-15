//! Prepaid positions and exact generation lookup for ordinary Cell accesses.
use super::{OrdinaryAccesses, Usage, UseState};
use crate::basis::cell::{Entry, Error, GenerationTable, Key, Slot, UseId, UseRecord};

/// Explicitly supplied ordinary Cell access metadata, not data-page storage.
/// It stays with the stable Cell position across instance reuse.
pub struct UseStorage<const CAPACITY: usize> {
    entries: [Entry<UseRecord<UseState>>; CAPACITY],
}

impl<const CAPACITY: usize> UseStorage<CAPACITY> {
    pub const fn new() -> Self {
        Self {
            entries: [const { Entry::EMPTY }; CAPACITY],
        }
    }
}

impl<const CAPACITY: usize> Default for UseStorage<CAPACITY> {
    fn default() -> Self {
        Self::new()
    }
}

impl OrdinaryAccesses {
    pub(in crate::basis::cell) fn new<const CAPACITY: usize>(
        storage: &'static mut UseStorage<CAPACITY>,
    ) -> Result<Self, Error> {
        if CAPACITY == 0 {
            return Err(Error::Capacity);
        }
        if Slot::new(CAPACITY).is_none() {
            return Err(Error::Capacity);
        }
        let scope = core::ptr::from_ref(storage).addr();
        let entries =
            GenerationTable::new(scope, &mut storage.entries).map_err(|_| Error::Capacity)?;
        Ok(Self {
            scope,
            entries,
            usage: Usage::NonExclusive { retained: 0 },
            exception: Default::default(),
        })
    }

    pub(super) fn key(&self, access: UseId) -> Key<usize> {
        let id = access.0;
        Key::new(self.scope, id.slot(), id.generation())
    }

    pub(super) fn original(&self, id: UseId) -> Result<&UseRecord<UseState>, Error> {
        self.entries
            .get(self.key(id))
            .filter(|record| record.id == id)
            .ok_or(Error::Scope)
    }

    pub(super) fn original_mut(&mut self, id: UseId) -> Result<&mut UseRecord<UseState>, Error> {
        let key = self.key(id);
        self.entries
            .get_mut(key)
            .filter(|record| record.id == id)
            .ok_or(Error::Scope)
    }

    pub(super) fn release_position(&mut self, key: Key<usize>) {
        self.entries.detach(key).expect("validated access");
        let (reclamation, _) = self.entries.reclaim(key).expect("detached access");
        self.entries
            .release(reclamation)
            .expect("settled access position");
    }

    pub(in crate::basis::cell) fn capacity(&self) -> usize {
        self.entries.capacity()
    }

    pub(in crate::basis::cell) fn published_at(
        &self,
        index: usize,
    ) -> Option<(Key<usize>, &UseRecord<UseState>)> {
        self.entries.published_at(index)
    }
}
