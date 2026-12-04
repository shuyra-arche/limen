//! Bounded logical retirement of an original Nest.

use super::{Error, MappingId};

impl super::State {
    /// Enter the original draining phase only after the last retained
    /// execution has settled. Native retirement remains independently owned.
    pub(crate) fn begin_drain(&mut self, id: super::NestId) -> Result<(), Error> {
        let record = self.record_mut(id)?;
        if record.phase == super::Phase::Open {
            return Err(Error::State);
        }
        if record.recoverable_refs != 0 {
            return Err(Error::Busy);
        }
        record.phase = super::Phase::Draining;
        Ok(())
    }

    /// One bounded logical cleanup step. Each real native owner advances its
    /// own effects independently after this shared address closure.
    pub(crate) fn retirement_work(
        &mut self,
        nest: super::NestId,
    ) -> Result<(Option<MappingId>, Option<(super::SpanId, super::SpanPhase)>), Error> {
        let record = self.record(nest)?;
        if record.phase != super::Phase::Draining || record.recoverable_refs != 0 {
            return Err(Error::Busy);
        }
        let mapping = self.address.mappings.next_retirement();
        if let Some(id) = mapping {
            self.address.mappings.close(id)?;
        }
        let span = self
            .address
            .spans
            .next_retirement()
            .and_then(|(id, phase, range)| {
                (phase == super::SpanPhase::Open || !self.address.mappings.overlaps(range))
                    .then_some((id, phase))
            });
        self.drain_rootless_context(nest)?;
        Ok((mapping, span))
    }

    pub(crate) fn check_span_release(&mut self, id: super::SpanId) -> Result<(), Error> {
        let span = self.address.spans.observe(id)?;
        if span.phase != super::SpanPhase::Shutting {
            return Err(Error::State);
        }
        if self.address.mappings.overlaps(span.range) {
            return Err(Error::Busy);
        }
        Ok(())
    }
}
