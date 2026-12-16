//! Independent prepaid source and request records, delivery and fault resolution.
pub mod delivery;
pub(crate) mod fault;
pub(crate) mod request;
mod view;
use super::{
    Error, NestStorage, Phase, SpanId, SpanPhase,
    bond::{Bond, RecoveryExtent},
};
use crate::basis::pend;
use crate::basis::{cell::Rights, flat::FlatId};
pub use delivery::FaultNotice;
use limen_treaty::model::PageRange;
pub use request::{
    RecoveryAddress, RecoveryAttempt, RecoveryDecision, RecoveryInput, RecoveryRequestId,
    RecoveryRequests,
};

/// Fixed source bindings and request/result records occupy independent
/// prepaid storage. Neither is an address reservation or a native effect.
pub(crate) struct RecoveryState {
    pub(super) sources: &'static mut [Option<Bond<pend::RegisteredUse>>],
    requests: &'static mut [request::Entry],
}

impl RecoveryState {
    pub(super) fn new() -> Self {
        Self {
            sources: &mut [],
            requests: &mut [],
        }
    }
}
pub struct RecoveryStorage<const N: usize>([Option<Bond<pend::RegisteredUse>>; N]);
impl<const N: usize> RecoveryStorage<N> {
    pub const fn new() -> Self {
        Self([const { None }; N])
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
        if !state.entry.is_fresh() || !state.recovery.sources.is_empty() {
            return Err(Error::State);
        }
        state.recovery.sources = &mut storage.0;
        Ok(())
    }
}

impl super::State {
    pub(super) fn check_recovery_address(&self, terms: RecoveryAddress) -> Result<Bond, Error> {
        self.checked_recovery_extent(terms)
            .map(|(source, _)| source)
    }

    pub(crate) fn checked_recovery_extent(
        &self,
        terms: RecoveryAddress,
    ) -> Result<(Bond, RecoveryExtent), Error> {
        let nest = terms.deck.nest();
        if terms.span.0.scope() != nest {
            return Err(Error::Scope);
        }
        if self.nest(nest)?.phase != Phase::Living
            || self.deck(terms.deck)?.phase() != Phase::Living
        {
            return Err(Error::Shut);
        }
        let span = self.address.spans.observe(terms.span)?;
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
        let extent = RecoveryExtent::resolve(span.range, terms.address, source.source)?;
        Ok((source, extent))
    }
}

impl crate::basis::nest::NestLocator<'_> {
    pub fn recovery_source_at(self, position: usize) -> Result<Option<RecoveryObservation>, Error> {
        let nest = self.id();
        self.slot.state.acquire(|state| {
            state.nest(nest)?;
            Ok(state
                .recovery
                .sources
                .get(position)
                .ok_or(Error::Capacity)?
                .as_ref()
                .map(|r| RecoveryObservation {
                    span: r.id,
                    flat: r.source.flat_id(),
                    pages: r.source.pages(),
                    ceiling: r.ceiling,
                }))
        })?
    }
}
