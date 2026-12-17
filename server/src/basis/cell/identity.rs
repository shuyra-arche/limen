use super::{ByteRange, Generation};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CellId {
    pub(super) slot: usize,
    pub(super) generation: Generation,
}

impl super::CellStorage {
    /// The original resident reference supplies its own coordinate. A saved
    /// generation still has to match the live state in that position.
    pub(in crate::basis::cell) fn identity(&self, generation: Generation) -> CellId {
        CellId {
            slot: core::ptr::from_ref(self).addr(),
            generation,
        }
    }
}

impl CellId {
    /// Match an output argument against a retained receipt. This tests
    /// the storage coordinate only. It cannot resolve a live instance.
    pub(in crate::basis) fn names_storage(self, storage: &super::CellStorage) -> bool {
        self.slot == core::ptr::from_ref(storage).addr()
    }
}

/// A byte interval in an exact Cell generation. This value identifies a
/// target; physical access still requires a live grant and an accepted use.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Slice {
    pub cell: CellId,
    pub bytes: ByteRange,
}
