//! Values shared with physical access grants. The Nest owns their issuance.
use crate::metal::identity::treaty::{Generation, Key, Slot};
use core::num::NonZeroUsize;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NestId {
    pub(super) scope: usize,
    pub(super) generation: Generation,
}

/// A Context position is scoped to its original Nest generation. Position zero
/// is supplied inline by the installed-root constructor. Paid directory slots
/// follow it and retain their independent generations.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContextId(Key<NestId>);

impl ContextId {
    pub(super) fn directory_position(self) -> Option<Key<()>> {
        let index = self.0.slot().index().checked_sub(1)?;
        Some(Key::new((), Slot::new(index)?, self.0.generation()))
    }

    pub(super) fn at(nest: NestId, position: Key<()>) -> Self {
        let slot = Slot::new(position.slot().index() + 1).expect("validated Context capacity");
        Self(Key::new(nest, slot, position.generation()))
    }

    pub(super) fn bootstrap(nest: NestId, generation: Generation) -> Self {
        Self(Key::new(nest, Slot::new(0).unwrap(), generation))
    }

    pub(in crate::basis) fn in_bootstrap_position(self) -> bool {
        self.0.slot().index() == 0
    }

    pub(super) fn position(self) -> Key<NestId> {
        self.0
    }

    pub fn nest(self) -> NestId {
        self.0.scope()
    }
}

/// Names the original resident control slot for bounded worker discovery.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RequesterSlotId(pub(super) NonZeroUsize);

/// One prepaid future association of an exact physical source with a Context.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RequesterReservation {
    pub(in crate::basis) context: ContextId,
    pub(in crate::basis) source: RequesterSlotId,
    pub(super) generation: Generation,
}
