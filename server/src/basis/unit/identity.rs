//! Exact Unit identities and historical creation roles.

use core::num::NonZeroU64;

use crate::metal::identity::treaty::Slot;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Scope(pub(super) usize);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnitId {
    pub(super) scope: Scope,
    pub(super) slot: Slot,
    pub(super) generation: NonZeroU64,
}

impl UnitId {
    pub(crate) fn scope(self) -> Scope {
        self.scope
    }

    pub(super) fn slot(self) -> usize {
        self.slot.index()
    }

    /// Stable ordering key inside the Unit's already-validated scope.
    pub(crate) fn index_key(self) -> (usize, NonZeroU64) {
        (self.slot.index(), self.generation)
    }
}
