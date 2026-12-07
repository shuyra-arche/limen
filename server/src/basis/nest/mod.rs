//! Logical address-space ownership and exact Context identity.

mod address;
mod authority;
mod completion;
mod construction;
pub(crate) mod deck;
mod error;
mod exclusion;
pub(crate) mod identity;
mod memo;
mod qualification;
pub(crate) mod recovery;
mod retirement;
mod span;
pub(crate) mod view;

use crate::basis::pend::UseTarget;
use crate::metal::{
    identity::treaty::{Generation, Key},
    sync::treaty::TurnLock,
};
use limen_treaty::model::NestRange;

use address::Address;
pub(super) use authority::{DeriveSeal, IssueSeal};
pub use authority::{NestReserve, RevocationProgress};
pub use completion::{
    MappingRetired, MappingRetirement, ProjectionRetired, ProjectionRetirement, ProtectCompletion,
    ProtectId, ProtectOutcome,
};
pub(super) use construction::FoundingSeal;
pub use construction::{NestClose, NestDestination, NestManagement, NestOwner, NestPublication};
use deck::Contexts;
pub use deck::{
    AssociationStorage, ContextClose, ContextObservation, ContextOperation, ContextPermit,
    ContextPublication, ContextRights, ContextStorage, CustodyPosition, MemberStorage,
};
pub(crate) use deck::{DeckLocator, PreparedSeat, Seat};
pub(super) use deck::{
    DeriveSeal as ContextDeriveSeal, FoundingSeal as ContextFoundingSeal,
    IssueSeal as ContextIssueSeal,
};
pub use error::{DeliveryError, Error};
pub use exclusion::{Exclusion, ExclusionStorage};
pub(crate) use identity::NestLocator;
pub use identity::{AssociationId, ContextId, NestId, QualificationId, RequesterSlotId};
pub(crate) use memo::MappingSource;
pub use memo::{MappingId, MappingObservation, MappingStorage, Placement};
pub use qualification::Qualification;
use recovery::RecoveryState;
pub(crate) use recovery::SpanLocator;
pub use recovery::{
    FaultNotice, RecoveryAddress, RecoveryAttempt, RecoveryDecision, RecoveryInput,
    RecoveryObservation, RecoveryRequestId, RecoveryRequests, RecoveryStorage, delivery,
};
pub use span::{SpanId, SpanObservation, SpanPhase, SpanStorage};
use view::ProjectionIndex;
pub use view::{
    ProjectRequest, ProjectionId, ProjectionObservation, ProjectionPhase, ProjectionProgress,
    ProjectionStorage, ProtectRequest,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    Open,
    Shutting,
    Draining,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Progress {
    Pending,
    Retired,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Observation {
    /// Explicit Internal address window when supplied at construction.
    pub domain: Option<NestRange>,
    pub phase: Phase,
    pub recoverable_refs: usize,
}

/// Locate a target in a source window after checking the original Nest interval.
pub(crate) fn relative_source_range(
    span: NestRange,
    target: NestRange,
    granule: limen_treaty::model::PageSize,
) -> Result<limen_treaty::model::ByteRange, Error> {
    use limen_treaty::model::ByteOffset;
    if !span.covers(target) || !span.start().get().is_multiple_of(granule.get()) {
        return Err(Error::Scope);
    }
    let offset = target.start().distance(span.start()).ok_or(Error::Scope)?;
    ByteOffset::new(offset.get())
        .range(target.length())
        .ok_or(Error::Scope)
}

impl NestId {
    pub(crate) fn use_target<K: 'static>(key: Key<Self>) -> UseTarget {
        let owner = key.scope();
        UseTarget::new::<K>(owner.scope, owner.generation, key.slot(), key.generation())
    }

    pub(crate) fn use_identity<K: 'static>(self, target: UseTarget) -> Option<Key<Self>> {
        let (slot, generation) = target.identity::<K>(self.scope, self.generation)?;
        Some(Key::new(self, slot, generation))
    }
}

/// Stable storage for the original Nest. Its identity remains discoverable
/// during Draining until the original whole-tree returns are acknowledged.
pub struct Nest {
    pub(crate) state: TurnLock<State>,
}

pub(crate) struct State {
    address: Address,
    recovery: RecoveryState,
    generation: Option<Generation>,
    record: Option<Record>,
    contexts: Contexts,
    projection_index: ProjectionIndex,
}

pub(crate) struct Record {
    origin: super::pend::RootRef,
    pub(crate) id: NestId,
    pub(crate) domain: Option<NestRange>,
    pub(crate) phase: Phase,
    pub(crate) recoverable_refs: usize,
}

impl State {
    pub(crate) fn record(&self, id: NestId) -> Result<&Record, Error> {
        self.record
            .as_ref()
            .filter(|record| record.id == id)
            .ok_or(Error::Gone)
    }

    fn record_mut(&mut self, id: NestId) -> Result<&mut Record, Error> {
        self.record
            .as_mut()
            .filter(|record| record.id == id)
            .ok_or(Error::Gone)
    }
}

impl Nest {
    pub fn new<const S: usize, const M: usize, const P: usize, const C: usize, const A: usize>(
        spans: &'static mut SpanStorage<S>,
        mappings: &'static mut MappingStorage<M>,
        projections: &'static mut ProjectionStorage<P>,
        contexts: &'static mut ContextStorage<C>,
        associations: &'static mut AssociationStorage<A>,
    ) -> Result<Self, Error> {
        let address = Address::new(spans, mappings)?;
        let projection_index = ProjectionIndex::new(projections)?;
        let contexts = Contexts::new(contexts, associations)?;
        Ok(Self {
            state: TurnLock::new(State {
                address,
                recovery: RecoveryState::new(),
                generation: None,
                record: None,
                contexts,
                projection_index,
            }),
        })
    }

    pub fn observe(&self, id: NestId) -> Result<Observation, Error> {
        self.state.acquire(|state| {
            let record = state.record(id)?;
            Ok(Observation {
                domain: record.domain,
                phase: record.phase,
                recoverable_refs: record.recoverable_refs,
            })
        })?
    }
}
