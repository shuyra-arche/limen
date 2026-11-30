//! Address-space owners and their resident translation trees.

#[cfg(limen_cooperative)]
mod internal;
pub mod table;

#[cfg(limen_cooperative)]
pub(crate) use internal::check_span_alignment;
#[cfg(limen_cooperative)]
pub(crate) use internal::{Binding, NestRef};
#[cfg(limen_cooperative)]
pub use internal::{
    Error, LocalNest, MappingId, MappingObservation, MappingPhase, MappingProgress, MappingRetired,
    MappingRetirement, MappingStorage, Nest, NestId, NestIssuer, NestReserve, Observation, Phase,
    Progress, RevocationProgress, SpanId, SpanObservation, SpanPhase, SpanStorage,
};
