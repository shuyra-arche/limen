//! Logical address ownership: reservations, mappings and retained exclusions.

mod exclusion;
pub(super) mod mapping;
mod span;

use super::{Error, NestId, Phase, ProjectionId, RequesterSlotId, State};
use crate::basis::pend::Registration;
use limen_treaty::model::NestRange;

pub use exclusion::{Exclusion, ExclusionStorage};
use mapping::MappingIndex;
pub(crate) use mapping::MappingSource;
pub use mapping::{MappingId, MappingObservation, MappingStorage, Placement};
pub(super) use span::Source;
use span::SpanIndex;
pub use span::{SpanId, SpanObservation, SpanPhase, SpanStorage};

/// All three independent address facts share the original Nest Turn.
pub(super) struct Address {
    pub(super) spans: SpanIndex,
    pub(super) mappings: MappingIndex,
    pub(super) exclusions: &'static mut [Option<Exclusion>],
}

impl Address {
    pub(super) fn new<const S: usize, const M: usize>(
        spans: &'static mut SpanStorage<S>,
        mappings: &'static mut MappingStorage<M>,
    ) -> Result<Self, Error> {
        Ok(Self {
            spans: SpanIndex::new(spans)?,
            mappings: MappingIndex::new(mappings)?,
            exclusions: &mut [],
        })
    }
}

impl State {
    pub(crate) fn check_reservation(&self, range: NestRange) -> Result<(), Error> {
        if self
            .record
            .as_ref()
            .and_then(|r| r.domain)
            .is_some_and(|domain| !domain.covers(range))
        {
            return Err(Error::Scope);
        }
        // Reservations own logical coordinates, not native effects. A retained
        // exclusion is checked when a new effect is admitted.
        if self.address.mappings.overlaps(range) {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    pub(crate) fn reserve_plain_span(
        &mut self,
        nest: NestId,
        range: NestRange,
    ) -> Result<SpanId, Error> {
        if self.record(nest)?.phase != Phase::Open {
            return Err(Error::Shut);
        }
        self.check_reservation(range)?;
        self.address.spans.reserve(nest, range)
    }

    pub(crate) fn span_authorization(&mut self, id: SpanId) -> Result<Option<Registration>, Error> {
        self.address.spans.authorization(id)
    }

    pub(crate) fn span_observation(&mut self, id: SpanId) -> Result<SpanObservation, Error> {
        self.address.spans.observe(id)
    }

    pub(crate) fn settle_span(&mut self, id: SpanId) -> Result<(), Error> {
        self.address.spans.settle(id)
    }

    pub(crate) fn has_projection_exclusion(
        &self,
        source: RequesterSlotId,
        projection: ProjectionId,
    ) -> bool {
        self.address
            .exclusions
            .iter()
            .flatten()
            .any(|duty| duty.source == source && duty.projection == projection)
    }

    pub(crate) fn has_source_exclusions(&self, source: RequesterSlotId) -> bool {
        self.address
            .exclusions
            .iter()
            .flatten()
            .any(|duty| duty.source == source)
    }
}
