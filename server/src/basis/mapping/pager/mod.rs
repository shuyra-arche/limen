//! Bind a logical source window to an exact reservation. Requests, routes,
//! recovered mappings and the two ends of a binding settle independently.
//! This module lives inside mapping to share its private Turn and keys.
//! The address layout and the logical layout never see either endpoint.
mod binding;
pub(in crate::basis) use binding::Binding;
pub(super) use binding::Source;
mod bond;
use bond::Bond;
pub mod delivery;
pub(crate) mod fault;
mod request;
mod resolution;
pub(crate) use resolution::Resolution;
mod view;
use super::{Error, NestStorage, Phase, SpanId, SpanPhase};
use crate::basis::{correspondence::MappedPage, hold::FlatId, material::Rights};
use crate::utils::{
    identity::treaty::{GenerationTable, Slot},
    index::slots::{Slots, Supply},
};
pub use delivery::FaultNotice;
use limen_treaty::model::PageRange;
use metal::memory::mmu::treaty::Privilege;
pub use request::{
    RecoveryAddress, RecoveryAttempt, RecoveryDecision, RecoveryInput, RecoveryRequestId,
    RecoveryRequests,
};

/// Fixed source bindings and request/result records occupy independent
/// prepaid storage. Neither is an address reservation or a native effect.
pub(super) struct Pager {
    sources: Slots<Bond>,
    requests: GenerationTable<'static, (), request::Request>,
    // The supplier limits concurrent recovered Memos independently of
    // request reuse. Each Memo is charged once through its last View.
    recovered_memos: usize,
}

impl Pager {
    pub(super) fn new() -> Self {
        Self {
            sources: Slots::embedded(),
            requests: GenerationTable::new((), &mut []).expect("empty request table"),
            recovered_memos: 0,
        }
    }

    fn has_memo_capacity(&self) -> bool {
        self.recovered_memos < self.requests.capacity()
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

pub type RecoveryStorage<const N: usize> = Supply<Bond, N>;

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
        if state.entry.generation.is_some() || state.pager.sources.capacity() != 0 {
            return Err(Error::State);
        }
        state.pager.sources = storage.slots();
        Ok(())
    }
}

impl super::State {
    pub(super) fn check_recovery_address(&self, terms: RecoveryAddress) -> Result<&Bond, Error> {
        self.checked_recovery_extent(terms)
            .map(|(source, _, _)| source)
    }

    fn checked_recovery_extent(
        &self,
        terms: RecoveryAddress,
    ) -> Result<(&Bond, MappedPage, Privilege), Error> {
        let nest = terms.deck.nest();
        if terms.span.nest() != nest {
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
        let (source, privilege) = self.source_for_deck(terms.span, terms.deck)?;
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
        Ok((source, extent, privilege))
    }
}

impl crate::basis::mapping::NestLocator<'_> {
    pub fn recovery_source_at(self, position: usize) -> Result<Option<RecoveryObservation>, Error> {
        let nest = self.id();
        self.slot.state.acquire(|state| {
            state.nest(nest)?;
            let sources = &state.pager.sources;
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
            let span = SpanId::at(nest, key);
            if state.recovery_position(span)? != at {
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
