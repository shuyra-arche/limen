//! Values shared with physical access grants. The Nest owns their issuance.
use super::{NestStorage, State};
use crate::utils::{
    identity::treaty::{Generation, Key, Location},
    sync::treaty::TurnLock,
};
use core::num::NonZeroUsize;

/// A stable position with one issued generation. It conveys no right
/// to observe or use the protected state.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct NestId(Location<NestStorage>);

impl NestId {
    pub(super) fn at(storage: &'static NestStorage, generation: Generation) -> Self {
        Self(Location {
            storage,
            generation,
        })
    }

    pub(super) fn storage(self) -> &'static NestStorage {
        self.0.storage
    }

    pub(super) fn generation(self) -> Generation {
        self.0.generation
    }

    pub(super) fn scope(self) -> usize {
        core::ptr::from_ref(self.storage()).addr()
    }

    pub(super) fn names_storage(self, storage: &NestStorage) -> bool {
        core::ptr::eq(self.storage(), storage)
    }
}

impl core::fmt::Debug for NestId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("NestId")
            .field("scope", &self.scope())
            .field("generation", &self.generation())
            .finish()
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
