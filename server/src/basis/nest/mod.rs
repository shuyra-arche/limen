//! Logical address-space ownership and exact Context identity.

use limen_treaty::model::NestRange;

mod error;
pub use error::{DeliveryError, Error};

mod authority;
mod construction;
mod exclusion;
pub use construction::{NestClose, NestManagement};
pub use exclusion::{Exclusion, ExclusionStorage};
pub(crate) mod identity;
pub use identity::{AssociationId, ContextId, NestId, QualificationId, RequesterSlotId};
mod qualification;
pub use qualification::Qualification;
pub(crate) mod context;
use context::ContextIndex;
pub use context::{
    AssociationStorage, ContextClose, ContextObservation, ContextOperation, ContextPermit,
    ContextPublication, ContextRights, ContextStorage, CustodyPosition, MemberStorage,
};
pub(crate) mod mapping;
pub(crate) use mapping::MappingSource;
pub(crate) mod projection;
pub(crate) mod recovery;
pub use recovery::{FaultNotice, delivery};
pub use recovery::{
    RecoveryAddress, RecoveryAttempt, RecoveryDecision, RecoveryInput, RecoveryObservation,
    RecoveryRequestId, RecoveryRequests, RecoveryStorage,
};
mod retirement;
mod span;
pub use authority::{NestReserve, RevocationProgress};
use mapping::MappingIndex;
pub use mapping::{MappingId, MappingObservation, MappingStorage, Placement};
use projection::ProjectionIndex;
pub use projection::{
    ProjectRequest, ProjectionId, ProjectionObservation, ProjectionPhase, ProjectionProgress,
    ProjectionStorage, ProtectRequest,
};
pub use retirement::{
    MappingRetired, MappingRetirement, ProjectionRetired, ProjectionRetirement, ProtectCompletion,
    ProtectId, ProtectOutcome,
};
use span::SpanIndex;
pub use span::{SpanId, SpanObservation, SpanPhase, SpanStorage};

mod state;
pub use state::Nest;
pub(crate) use state::{ContextRef, NestLocator, Record, State};
pub(crate) use state::{ExecutionRef, PreparedExecution};

use crate::basis::pend::UseTarget;
use crate::metal::{
    identity::treaty::{Generation, Key},
    sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnWorkspace},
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
