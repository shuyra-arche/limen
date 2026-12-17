//! Logical address ownership: reservations, memos and retained exclusions.

use super::{
    DeckId, Error, Exclusion, MemoId, MemoStorage, NestId, Phase, PierId, SpanId, SpanObservation,
    SpanStorage, State, ViewId,
};
use crate::basis::pend::Registration;
use limen_treaty::model::{NestAddress, NestRange};

use super::{memo::Memo, region::Regions, span::Span};

/// All three independent address facts share the original Nest Turn.
pub(crate) struct Address {
    pub(super) spans: Regions<Span>,
    pub(super) memos: Regions<Memo>,
    pub(super) exclusions: &'static mut [Option<Exclusion>],
}

impl Address {
    pub(super) fn new<const S: usize, const M: usize>(
        spans: &'static mut SpanStorage<S>,
        memos: &'static mut MemoStorage<M>,
    ) -> Result<Self, Error> {
        Ok(Self {
            spans: Regions::new(&mut spans.0)?,
            memos: Regions::new(&mut memos.0)?,
            exclusions: &mut [],
        })
    }

    /// First fit in a previously restricted private window. A conflict
    /// advances past at least one retained entry, even while it is closing.
    pub(crate) fn stack_candidate(
        &self,
        window: NestRange,
        bytes: u64,
    ) -> Result<NestRange, Error> {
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
                .spans
                .conflict(range)
                .or_else(|| self.memos.conflict(range))
            else {
                return Ok(range);
            };
            cursor = hit.end().get();
        }
    }

    pub(crate) fn span_authorization(&self, id: SpanId) -> Result<Option<Registration>, Error> {
        self.spans.authorization(id)
    }

    pub(crate) fn span_observation(&self, id: SpanId) -> Result<SpanObservation, Error> {
        self.spans.observe(id)
    }

    pub(crate) fn memo_at(&self, address: NestAddress) -> Option<MemoId> {
        self.memos.at(address).map(|(id, _)| id)
    }

    pub(crate) fn memo_range(&self, id: MemoId) -> Result<NestRange, Error> {
        Ok(self.memos.original(id)?.range)
    }

    pub(crate) fn has_view_exclusion(&self, source: PierId, view: ViewId) -> bool {
        self.exclusions
            .iter()
            .flatten()
            .any(|duty| duty.source == source && duty.view == view)
    }

    pub(crate) fn has_source_exclusions(&self, source: PierId) -> bool {
        self.exclusions
            .iter()
            .flatten()
            .any(|duty| duty.source == source)
    }
    pub(crate) fn allows_new_effect(&self, range: NestRange) -> Result<(), Error> {
        if self
            .exclusions
            .iter()
            .flatten()
            .any(|duty| duty.range.overlaps(range))
        {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    pub(crate) fn has_exclusions(&self) -> bool {
        self.exclusions.iter().any(Option::is_some)
    }

    pub(crate) fn has_deck_exclusions(&self, deck: DeckId) -> bool {
        self.exclusions
            .iter()
            .flatten()
            .any(|duty| duty.view.deck() == deck)
    }

    pub(crate) fn vacant_exclusion(&self) -> Result<usize, Error> {
        self.exclusions
            .iter()
            .position(Option::is_none)
            .ok_or(Error::Capacity)
    }

    pub(crate) fn check_exclusion(&self, duty: Exclusion) -> Result<(), Error> {
        self.exclusions
            .contains(&Some(duty))
            .then_some(())
            .ok_or(Error::Gone)
    }
}

impl State {
    pub(crate) fn check_reservation(&self, range: NestRange) -> Result<(), Error> {
        if self
            .entry
            .state
            .as_ref()
            .and_then(|r| r.domain)
            .is_some_and(|domain| !domain.covers(range))
        {
            return Err(Error::Scope);
        }
        // Reservations own logical coordinates, not native effects. A retained
        // exclusion is checked when a new effect is admitted.
        if self.address.memos.overlaps(range) {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    pub(crate) fn reserve_stack_span(
        &mut self,
        nest: NestId,
        range: NestRange,
        payload: limen_treaty::model::NestAddress,
    ) -> Result<SpanId, Error> {
        if self.nest(nest)?.phase != Phase::Living {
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
        if self.nest(nest)?.phase != Phase::Living {
            return Err(Error::Shut);
        }
        self.check_reservation(range)?;
        self.address.spans.reserve(nest, range)
    }

    pub(crate) fn settle_span(&mut self, id: SpanId) -> Result<(), Error> {
        self.address.spans.settle(id)
    }
}

impl Address {
    pub(super) fn is_settled(&self) -> bool {
        self.spans.is_empty() && self.memos.is_empty() && !self.has_exclusions()
    }
    pub(super) fn retirement_work(
        &mut self,
    ) -> Result<
        (
            Option<super::MemoId>,
            Option<(super::SpanId, super::SpanPhase)>,
        ),
        Error,
    > {
        use super::SpanPhase;
        let memo = self.memos.next_retirement();
        if let Some(id) = memo {
            self.memos.close(id)?;
        }
        let span = self.spans.next_retirement().and_then(|(id, phase, range)| {
            (phase == SpanPhase::Open || !self.memos.overlaps(range)).then_some((id, phase))
        });
        Ok((memo, span))
    }
}
