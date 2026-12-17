//! Prepaid positions and exact generation lookup for general Cell uses.
use super::{GeneralUses, UseState};
use crate::basis::cell::{Entry, Error, GenerationTable, Key, Slot, UseId, UseRecord};

/// Explicitly supplied general Cell access metadata, not data-page storage.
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

impl GeneralUses {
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
            entries,
            exclusive: false,
            exception: crate::utils::identity::treaty::LocalPosition {
                generation: None,
                audience: (),
                state: None,
            },
        })
    }

    pub(super) fn key(&self, access: UseId) -> Key<usize> {
        let id = access.0;
        Key::new(self.entries.scope(), id.slot(), id.generation())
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
