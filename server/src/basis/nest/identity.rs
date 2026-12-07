//! Values shared with physical access grants. The Nest owns their issuance.
use super::{Nest, State};
use crate::metal::{
    identity::treaty::{Generation, Key},
    sync::treaty::TurnLock,
};
use core::num::NonZeroUsize;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NestId {
    pub(crate) scope: usize,
    pub(crate) generation: Generation,
}

/// A directory position and generation within the original Nest.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DeckId(Key<NestId>);

impl DeckId {
    pub(crate) fn directory_position(self) -> Key<()> {
        Key::new((), self.0.slot(), self.0.generation())
    }

    pub(crate) fn at(nest: NestId, position: Key<()>) -> Self {
        Self(Key::new(nest, position.slot(), position.generation()))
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

/// The exact association of a qualified requester with a Context. A prepaid
/// reservation names this same identity before the original binding begins.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LinkId {
    pub(crate) context: DeckId,
    pub(crate) source: PierId,
    pub(crate) generation: Generation,
}

impl LinkId {
    pub fn context(self) -> DeckId {
        self.context
    }

    pub fn source(self) -> PierId {
        self.source
    }
}

/// Locates the Nest itself, independently of its Decks and native owners.
#[derive(Clone, Copy)]
pub(crate) struct NestLocator {
    pub(crate) slot: &'static Nest,
    pub(crate) id: NestId,
}

impl NestLocator {
    pub(crate) fn new(slot: &'static Nest, id: NestId) -> Self {
        Self { slot, id }
    }

    pub(crate) fn id(self) -> NestId {
        self.id
    }

    pub(crate) fn state(self) -> &'static TurnLock<State> {
        &self.slot.state
    }
}
