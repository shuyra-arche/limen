//! Values shared with physical access grants. The Nest owns their issuance.
use super::{NestStorage, State};
use crate::utils::{
    identity::treaty::{Generation, Key},
    sync::treaty::TurnLock,
};
use core::num::NonZeroUsize;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NestId {
    pub(crate) scope: usize,
    pub(crate) generation: Generation,
}

impl NestId {
    // Publication fixes a nonempty State in the original NestStorage.
    // Both the initial issue and later validation use that same position.
    pub(super) fn at(state: &State, generation: Generation) -> Self {
        Self {
            scope: core::ptr::from_ref(state).addr(),
            generation,
        }
    }

    pub(super) fn names_storage(self, storage: &NestStorage) -> bool {
        storage.state.holds_value_at(self.scope)
    }
}

/// A directory position and generation within the original Nest.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DeckId(Key<NestId>);

impl DeckId {
    pub(crate) fn directory_position(self) -> Key<()> {
        self.0.local()
    }

    pub(crate) fn at(nest: NestId, position: Key<()>) -> Self {
        Self(position.in_scope(nest))
    }

    pub fn nest(self) -> NestId {
        self.0.scope()
    }
}

/// Identifies the permanent admission scope supplied by its original issuer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QualificationId(pub(crate) NonZeroUsize);

/// Names the original resident control slot within the issuer's scope.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PierId {
    pub(crate) qualification: QualificationId,
    pub(crate) slot: NonZeroUsize,
}

impl PierId {
    pub fn qualification(self) -> QualificationId {
        self.qualification
    }
}

/// The exact link of a qualified pier with a Deck. A prepaid
/// reservation names this same identity before the original binding begins.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LinkId {
    pub(crate) deck: DeckId,
    pub(crate) source: PierId,
    pub(crate) generation: Generation,
}

impl LinkId {
    pub fn deck(self) -> DeckId {
        self.deck
    }

    pub fn source(self) -> PierId {
        self.source
    }
}

/// Locates the Nest itself, independently of its Decks and native owners.
#[derive(Clone, Copy)]
pub struct NestLocator<'a> {
    pub(crate) slot: &'a NestStorage,
    pub(crate) id: NestId,
}

impl NestStorage {
    pub fn locate(&self, id: NestId) -> NestLocator<'_> {
        NestLocator::new(self, id)
    }
}
impl<'a> NestLocator<'a> {
    pub(crate) fn new(slot: &'a NestStorage, id: NestId) -> Self {
        Self { slot, id }
    }

    pub fn id(self) -> NestId {
        self.id
    }

    pub(crate) fn state(self) -> &'a TurnLock<State> {
        &self.slot.state
    }
}
