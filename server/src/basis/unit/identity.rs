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

    #[cfg(any(limen_target, test))]
    pub(super) fn slot(self) -> usize {
        self.slot.index()
    }
}

/// Creation identities are historical values. Neither role grants authority
/// over the child or retains its creator's record.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Origin {
    pub creator: Option<UnitId>,
    pub supervisor: Option<UnitId>,
}
