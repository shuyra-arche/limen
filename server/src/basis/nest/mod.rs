//! Logical address-space ownership and exact Context identity.

use limen_treaty::model::NestRange;

mod error;
pub use error::{DeliveryError, Error};
mod lifecycle;
pub use lifecycle::{ProjectionPhase, ProjectionProgress};

#[cfg(limen_target)]
mod authority;
#[cfg(limen_target)]
mod construction;
#[cfg(limen_target)]
mod exclusion;
#[cfg(limen_target)]
pub use construction::{NestClose, NestManagement};
#[cfg(limen_target)]
pub use exclusion::{Exclusion, ExclusionStorage};
pub(crate) mod identity;
pub use identity::{AssociationId, ContextId, NestId, QualificationId, RequesterSlotId};
mod qualification;
pub use qualification::Qualification;
#[cfg(limen_target)]
pub(crate) mod context;
#[cfg(limen_target)]
use context::ContextIndex;
#[cfg(limen_target)]
pub use context::{
    AssociationStorage, ContextClose, ContextObservation, ContextOperation, ContextPermit,
    ContextPublication, ContextRights, ContextStorage, CustodyPosition, MemberStorage,
};
#[cfg(limen_target)]
pub(crate) mod mapping;
#[cfg(limen_target)]
pub(crate) use mapping::{MappingSource, UNIT_VIEW_LIMIT};
#[cfg(limen_target)]
pub(crate) mod recovery;
#[cfg(limen_target)]
pub use recovery::{FaultNotice, delivery};
#[cfg(limen_target)]
pub use recovery::{
    RecoveryAddress, RecoveryAttempt, RecoveryDecision, RecoveryInput, RecoveryObservation,
    RecoveryRequestId, RecoveryRequests, RecoveryStorage,
};
#[cfg(limen_target)]
mod retirement;
#[cfg(limen_target)]
mod span;
#[cfg(limen_target)]
pub use authority::{NestReserve, RevocationProgress};
#[cfg(limen_target)]
pub use mapping::{
    MappingId, MappingObservation, MappingStorage, Placement, ProjectRequest, ProjectionId,
    ProjectionObservation, ProjectionStorage, ProtectRequest,
};
#[cfg(limen_target)]
use mapping::{MappingIndex, ProjectionIndex};
#[cfg(limen_target)]
pub use retirement::{
    MappingRetired, MappingRetirement, ProjectionRetired, ProjectionRetirement, ProtectCompletion,
    ProtectId, ProtectOutcome,
};
#[cfg(limen_target)]
use span::SpanIndex;
#[cfg(limen_target)]
pub use span::{SpanId, SpanObservation, SpanPhase, SpanStorage};

#[cfg(limen_target)]
mod state;
#[cfg(limen_target)]
pub use state::Nest;
#[cfg(limen_target)]
pub(crate) use state::{ContextRef, NestLocator, Record, State};
#[cfg(limen_target)]
pub(crate) use state::{ExecutionRef, PreparedExecution};

#[cfg(limen_target)]
use crate::basis::pend::UseTarget;
#[cfg(limen_target)]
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
#[cfg(limen_target)]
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

#[cfg(limen_target)]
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
