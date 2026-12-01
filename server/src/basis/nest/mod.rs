//! Address-space owners and their actual translation relations.

#[cfg(limen_cooperative)]
mod internal;

#[cfg(limen_cooperative)]
pub(crate) use internal::check_span_alignment;
#[cfg(limen_cooperative)]
pub(crate) use internal::{Binding, ExecutionRef};
#[cfg(limen_cooperative)]
pub use internal::{
    ContextId, ContextObservation, ContextPermit, ContextRights, ContextStorage, CpuContextSlot,
    CpuProgress, CpuUse, DmaDirection, Error, LocalNest, MappingId, MappingObservation,
    MappingRetired, MappingRetirement, MappingStorage, MemberStorage, Nest, NestId, NestIssuer,
    NestReserve, Observation, Phase, Placement, Progress, ProjectRequest, ProjectionId,
    ProjectionObservation, ProjectionPhase, ProjectionProgress, ProjectionStorage, ProtectRequest,
    RequesterAssociation, RequesterControl, RequesterDma, RequesterProgress, RequesterSlot,
    RequesterSlotId, RevocationProgress, SpanId, SpanObservation, SpanPhase, SpanStorage,
};
