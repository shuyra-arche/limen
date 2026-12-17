//! Independent prepaid source and request records, delivery and fault resolution.
pub mod delivery;
pub(crate) mod fault;
pub(crate) mod request;
mod view;
use super::{Error, NestStorage, Phase, SpanId, SpanPhase, bond::Bond};
use crate::basis::{cell::Rights, correspondence::MappedPage, flat::FlatId};
use crate::utils::{
    identity::treaty::Slot,
    index::slots::{Entry, Slots},
};
pub use delivery::FaultNotice;
use limen_treaty::model::PageRange;
pub use request::{
    RecoveryAddress, RecoveryAttempt, RecoveryDecision, RecoveryInput, RecoveryRequestId,
    RecoveryRequests,
};

/// Fixed source bindings and request/result records occupy independent
/// prepaid storage. Neither is an address reservation or a native effect.
pub(crate) struct RecoveryState {
    pub(super) sources: Slots<Bond>,
    requests: &'static mut [request::Position],
    // The supplier limits concurrent recovered Memos independently of
    // request reuse. Each Memo is charged once through its last View.
    recovered_memos: usize,
}

impl RecoveryState {
    pub(super) fn new() -> Self {
        Self {
            sources: Slots::new(&mut []),
            requests: &mut [],
            recovered_memos: 0,
        }
    }

    pub(crate) fn has_memo_capacity(&self) -> bool {
        self.recovered_memos < self.requests.len()
    }

    pub(super) fn charge_memo(&mut self) {
        assert!(self.has_memo_capacity());
        self.recovered_memos += 1;
    }

    pub(super) fn release_memo(&mut self) {
        self.recovered_memos = self
            .recovered_memos
            .checked_sub(1)
            .expect("retained recovered Memo");
    }
}

pub struct RecoveryStorage<const N: usize>([Entry<Bond>; N]);
impl<const N: usize> RecoveryStorage<N> {
    pub const fn new() -> Self {
        Self([const { Entry::EMPTY }; N])
    }
}
impl<const N: usize> Default for RecoveryStorage<N> {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecoveryObservation {
    pub span: SpanId,
    pub flat: FlatId,
    pub pages: PageRange,
    pub ceiling: Rights,
}

impl NestStorage {
    pub fn track_recovery_sources<const N: usize>(
        &mut self,
        storage: &'static mut RecoveryStorage<N>,
    ) -> Result<(), Error> {
        if N == 0 {
            return Err(Error::Capacity);
        }
        let state = self.state.get_mut();
        if state.entry.generation.is_some() || state.recovery.sources.capacity() != 0 {
            return Err(Error::State);
        }
        state.recovery.sources = Slots::new(&mut storage.0);
        Ok(())
    }
}

impl super::State {
    pub(super) fn check_recovery_address(&self, terms: RecoveryAddress) -> Result<&Bond, Error> {
        self.checked_recovery_extent(terms)
            .map(|(source, _)| source)
    }

    pub(crate) fn checked_recovery_extent(
        &self,
        terms: RecoveryAddress,
    ) -> Result<(&Bond, MappedPage), Error> {
        let nest = terms.deck.nest();
        if terms.span.0.scope() != nest {
            return Err(Error::Scope);
        }
        if self.nest(nest)?.phase != Phase::Living
            || self.deck(terms.deck)?.phase() != Phase::Living
        {
            return Err(Error::Shut);
        }
        let span = self.span_observation(terms.span)?;
        if span.phase != SpanPhase::Open {
            return Err(Error::Shut);
        }
        let source = self.recovery_for(terms.span)?;
        source.privilege(terms.deck)?;
        if source.draining {
            return Err(Error::Shut);
        }
        if !source.ceiling.covers(terms.access) {
            return Err(Error::Scope);
        }
        let extent = source
            .source
            .coordinates()
            .locate(span.range, terms.address)
            .ok_or(Error::Scope)?;
        Ok((source, extent))
    }
}

impl crate::basis::nest::NestLocator<'_> {
    pub fn recovery_source_at(self, position: usize) -> Result<Option<RecoveryObservation>, Error> {
        let nest = self.id();
        self.slot.state.acquire(|state| {
            state.nest(nest)?;
            let sources = &state.recovery.sources;
            if position >= sources.capacity() {
                return Err(Error::Capacity);
            }
            // One Bond per published Span. A position beyond the Span
            // namespace can never be occupied, even if supplied.
            let Some(at) = Slot::new(position) else {
                return Ok(None);
            };
            let Some(bond) = sources.at(at) else {
                return Ok(None);
            };
            let (key, _) = state
                .spans
                .records()
                .published_at(bond.span.index())
                .ok_or(Error::Gone)?;
            let span = SpanId(state.region_key(key));
            if span.0.scope() != nest || state.recovery_position(span)? != at {
                return Err(Error::Gone);
            }
            Ok(Some(RecoveryObservation {
                span,
                flat: bond.source.flat_id(),
                pages: bond.source.coordinates().pages,
                ceiling: bond.ceiling,
            }))
        })?
    }
}
