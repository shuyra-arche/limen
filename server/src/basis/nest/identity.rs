//! Values shared with physical access grants. The Nest owns their issuance.
use super::{NestStorage, State};
use crate::utils::{
    identity::treaty::{Generation, GenerationTable, Key, Location, ReserveError},
    sync::treaty::TurnLock,
};
use core::{fmt, marker::PhantomData, num::NonZeroUsize};

/// A stable position with one issued generation. It conveys no right
/// to observe or use the protected state.
pub type NestId = EntryId<NestStorage, Location<NestStorage>>;

impl NestId {
    pub(super) fn at(storage: &'static NestStorage, generation: Generation) -> Self {
        Self(
            Location {
                storage,
                generation,
            },
            PhantomData,
        )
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

/// Nest issues its own position and the positions in its directories.
/// The record type separates equal keys in distinct directories. The
/// original storage has a location, not a parent or a local slot.
pub struct EntryId<Record, Position = Key<NestId>>(Position, PhantomData<fn() -> Record>);

impl<Record, P: Copy> Copy for EntryId<Record, P> {}
impl<Record, P: Copy> Clone for EntryId<Record, P> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<Record, P: PartialEq> PartialEq for EntryId<Record, P> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}
impl<Record, P: Eq> Eq for EntryId<Record, P> {}
impl<Record> fmt::Debug for EntryId<Record> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EntryId")
            .field("record", &core::any::type_name::<Record>())
            .field("key", &self.0)
            .finish()
    }
}

impl<Record> EntryId<Record> {
    pub fn nest(self) -> NestId {
        self.0.scope()
    }

    pub(super) fn local(self) -> Key<()> {
        self.0.local()
    }

    pub(super) fn at(nest: NestId, position: Key<()>) -> Self {
        Self(position.in_scope(nest), PhantomData)
    }

    pub(super) fn next(
        nest: NestId,
        records: &GenerationTable<'_, (), Record>,
    ) -> Result<Self, super::Error> {
        let position = records.next_key().map_err(|error| match error {
            ReserveError::IdentityExhausted => super::Error::Exhausted,
            _ => super::Error::Capacity,
        })?;
        Ok(Self::at(nest, position))
    }

    // Some grants protect a different relation at the same entry, e.g.
    // a fault route at a Span. Preserve that role through revocation.
    pub(super) fn target_for<Role: 'static>(self) -> crate::basis::pend::UseTarget {
        NestId::use_target::<Role>(self.0)
    }

    pub(super) fn for_target<Role: 'static>(
        nest: NestId,
        target: crate::basis::pend::UseTarget,
    ) -> Option<Self> {
        Some(Self(nest.use_identity::<Role>(target)?, PhantomData))
    }
}

impl<Record: 'static> EntryId<Record> {
    pub(in crate::basis) fn use_target(self) -> crate::basis::pend::UseTarget {
        self.target_for::<Self>()
    }

    pub(super) fn from_use(nest: NestId, target: crate::basis::pend::UseTarget) -> Option<Self> {
        Self::for_target::<Self>(nest, target)
    }
}

/// A directory position and generation within the original Nest.
pub type DeckId = EntryId<super::deck::Deck>;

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
