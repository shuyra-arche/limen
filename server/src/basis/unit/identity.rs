//! Exact Unit identities and historical creation roles.

use core::num::NonZeroU64;

use crate::utils::identity::treaty::Slot;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Scope(pub(super) usize);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnitId {
    pub(super) scope: Scope,
    pub(super) slot: Slot,
    pub(super) generation: NonZeroU64,
}

/// Unit bindings do not change within one live Unit generation. This is
/// not an authority and does not keep the binding or the Unit alive.
#[cfg(limen_target)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ExecutionBindingId(UnitId);

impl UnitId {
    #[cfg(limen_target)]
    pub(crate) fn binding(self) -> ExecutionBindingId {
        ExecutionBindingId(self)
    }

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
