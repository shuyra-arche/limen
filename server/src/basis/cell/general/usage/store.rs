//! Prepaid positions and exact generation lookup for general Cell uses.
use super::{GeneralUses, UseRecord};
use crate::basis::cell::{Entry, Error, GenerationTable, Slot};

/// Explicitly supplied general Cell access metadata, not data-page storage.
/// It stays with the stable Cell position across instance reuse.
pub struct UseStorage<const CAPACITY: usize> {
    entries: [Entry<UseRecord>; CAPACITY],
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
        let entries =
            GenerationTable::new((), &mut storage.entries).map_err(|_| Error::Capacity)?;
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

    pub(in crate::basis::cell) fn capacity(&self) -> usize {
        self.entries.capacity()
    }
}
