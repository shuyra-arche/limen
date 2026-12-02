//! Values shared with physical access grants. The Nest owns their issuance.
use crate::metal::identity::treaty::{Generation, Key};
use core::num::NonZeroUsize;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NestId {
    pub(super) scope: usize,
    pub(super) generation: Generation,
}

/// A directory position and generation within the original Nest.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContextId(Key<NestId>);

impl ContextId {
    pub(super) fn directory_position(self) -> Key<()> {
        Key::new((), self.0.slot(), self.0.generation())
    }

    pub(super) fn at(nest: NestId, position: Key<()>) -> Self {
        Self(Key::new(nest, position.slot(), position.generation()))
    }

    pub fn nest(self) -> NestId {
        self.0.scope()
    }
}

/// Identifies the permanent admission scope supplied by its original issuer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QualificationId(pub(super) NonZeroUsize);

/// Names the original resident control slot within the issuer's scope.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RequesterSlotId {
    pub(super) qualification: QualificationId,
    pub(super) slot: NonZeroUsize,
}

impl RequesterSlotId {
    pub fn qualification(self) -> QualificationId {
        self.qualification
    }
}

/// The exact association of a qualified requester with a Context. A prepaid
/// reservation names this same identity before the original binding begins.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AssociationId {
    pub(in crate::basis) context: ContextId,
    pub(in crate::basis) source: RequesterSlotId,
    pub(super) generation: Generation,
}

impl AssociationId {
    pub fn context(self) -> ContextId {
        self.context
    }

    pub fn source(self) -> RequesterSlotId {
        self.source
    }
}
