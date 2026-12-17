//! Prepaid positions and exact generation lookup for general Cell uses.
use super::{GeneralUses, UseRecord};
use crate::{
    basis::cell::{Error, Slot},
    utils::identity::treaty::TableStorage,
};

/// Explicitly supplied general Cell access metadata, not data-page storage.
/// It stays with the stable Cell position across instance reuse.
pub type UseStorage<const N: usize> = TableStorage<UseRecord, N>;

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
        let entries = storage.table(()).map_err(|_| Error::Capacity)?;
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
