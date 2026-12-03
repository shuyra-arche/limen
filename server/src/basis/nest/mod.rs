//! Logical address-space ownership and exact Context identity.

use limen_treaty::model::NestRange;

mod error;
pub use error::{DeliveryError, Error};

#[cfg(any(limen_target, test))]
mod authority;
#[cfg(any(limen_target, test))]
mod construction;
#[cfg(any(limen_target, test))]
mod exclusion;
#[cfg(any(limen_target, test))]
pub use construction::{NestClose, NestManagement};
#[cfg(any(limen_target, test))]
pub use exclusion::{Exclusion, ExclusionStorage};
pub(crate) mod identity;
pub use identity::{AssociationId, ContextId, NestId, QualificationId, RequesterSlotId};
mod qualification;
pub use qualification::Qualification;
#[cfg(any(limen_target, test))]
pub(crate) mod context;
#[cfg(any(limen_target, test))]
use context::ContextIndex;
#[cfg(any(limen_target, test))]
pub use context::{
    AssociationStorage, ContextClose, ContextObservation, ContextOperation, ContextPermit,
    ContextPublication, ContextRights, ContextStorage, CustodyPosition, MemberStorage,
};
#[cfg(any(limen_target, test))]
pub(crate) mod mapping;
#[cfg(limen_target)]
pub(crate) use mapping::{MappingSource, UNIT_VIEW_LIMIT};
#[cfg(any(limen_target, test))]
pub(crate) mod recovery;
#[cfg(any(limen_target, test))]
pub use recovery::{FaultNotice, delivery};
#[cfg(any(limen_target, test))]
pub use recovery::{
    RecoveryAddress, RecoveryAttempt, RecoveryDecision, RecoveryInput, RecoveryObservation,
    RecoveryRequestId, RecoveryRequests, RecoveryStorage,
};
#[cfg(any(limen_target, test))]
mod retirement;
#[cfg(any(limen_target, test))]
mod span;
#[cfg(any(limen_target, test))]
pub use authority::{NestReserve, RevocationProgress};
#[cfg(any(limen_target, test))]
pub use mapping::{
    MappingId, MappingObservation, MappingStorage, Placement, ProjectRequest, ProjectionId,
    ProjectionObservation, ProjectionPhase, ProjectionProgress, ProjectionStorage, ProtectRequest,
};
#[cfg(any(limen_target, test))]
use mapping::{MappingIndex, ProjectionIndex};
#[cfg(any(limen_target, test))]
pub use retirement::{
    MappingRetired, MappingRetirement, ProjectionRetired, ProjectionRetirement, ProtectCompletion,
    ProtectId, ProtectOutcome,
};
#[cfg(any(limen_target, test))]
use span::SpanIndex;
#[cfg(any(limen_target, test))]
pub use span::{SpanId, SpanObservation, SpanPhase, SpanStorage};

#[cfg(any(limen_target, test))]
mod state;
#[cfg(any(limen_target, test))]
pub use state::Nest;
#[cfg(any(limen_target, test))]
pub(crate) use state::{ContextRef, NestLocator, Record, State};
#[cfg(limen_target)]
pub(crate) use state::{ExecutionRef, PreparedExecution};

#[cfg(any(limen_target, test))]
use crate::basis::pend::UseTarget;
#[cfg(any(limen_target, test))]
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
#[cfg(any(limen_target, test))]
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

#[cfg(any(limen_target, test))]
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
