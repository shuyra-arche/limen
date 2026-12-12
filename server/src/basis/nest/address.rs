//! Logical address ownership: reservations, mappings and retained exclusions.

use super::{
    Error, Exclusion, MemoStorage, NestId, Phase, PierId, SpanId, SpanObservation, SpanStorage,
    State, ViewId,
};
use crate::basis::pend::Registration;
use limen_treaty::model::NestRange;

use super::memo::MemoIndex;
use super::span::SpanIndex;

/// All three independent address facts share the original Nest Turn.
pub(super) struct Address {
    pub(super) spans: SpanIndex,
    pub(super) mappings: MemoIndex,
    pub(super) exclusions: &'static mut [Option<Exclusion>],
}

impl Address {
    pub(super) fn new<const S: usize, const M: usize>(
        spans: &'static mut SpanStorage<S>,
        mappings: &'static mut MemoStorage<M>,
    ) -> Result<Self, Error> {
        Ok(Self {
            spans: SpanIndex::new(spans)?,
            mappings: MemoIndex::new(mappings)?,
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

    /// First fit in a previously restricted private window. A conflict
    /// advances past at least one retained entry, even while it is closing.
    pub(crate) fn stack_candidate(
        &self,
        window: NestRange,
        bytes: u64,
    ) -> Result<NestRange, Error> {
        use limen_treaty::model::NestAddress;
        use metal::memory::mmu::internal::PAGE_BYTES;
        let mut cursor = window.start().get().max(PAGE_BYTES);
        loop {
            let start = cursor
                .checked_next_multiple_of(PAGE_BYTES)
                .ok_or(Error::Scope)?;
            let end = start.checked_add(bytes).ok_or(Error::Scope)?;
            if end > window.end().get() {
                return Err(Error::Capacity);
            }
            let range = NestRange::new(NestAddress::new(start), NestAddress::new(end))
                .ok_or(Error::Scope)?;
            let Some(hit) = self
                .address
                .spans
                .conflict(range)
                .or_else(|| self.address.mappings.conflict(range))
            else {
                return Ok(range);
            };
            cursor = hit.end().get();
        }
    }

    pub(crate) fn reserve_stack_span(
        &mut self,
        nest: NestId,
        range: NestRange,
        payload: limen_treaty::model::NestAddress,
    ) -> Result<SpanId, Error> {
        if self.record(nest)?.phase != Phase::Living {
            return Err(Error::Shut);
        }
        self.check_reservation(range)?;
        self.address.spans.reserve_suffix(nest, range, payload)
    }

    pub(crate) fn reserve_plain_span(
        &mut self,
        nest: NestId,
        range: NestRange,
    ) -> Result<SpanId, Error> {
        if self.record(nest)?.phase != Phase::Living {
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

    pub(crate) fn has_view_exclusion(&self, source: PierId, projection: ViewId) -> bool {
        self.address
            .exclusions
            .iter()
            .flatten()
            .any(|duty| duty.source == source && duty.projection == projection)
    }

    pub(crate) fn has_source_exclusions(&self, source: PierId) -> bool {
        self.address
            .exclusions
            .iter()
            .flatten()
            .any(|duty| duty.source == source)
    }
}
