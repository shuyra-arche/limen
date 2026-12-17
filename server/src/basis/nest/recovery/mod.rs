//! Independent prepaid source and request records, delivery and fault resolution.
pub mod delivery;
pub(crate) mod fault;
pub(crate) mod request;
mod view;
use super::{
    Error, NestStorage, Phase, SpanId, SpanPhase,
    bond::{Binding, Bond},
};
use crate::basis::{
    cell::Rights,
    correspondence::MappedPage,
    flat::{BoundSource, FlatId, HeldAt, Publication, SlotId},
};
use crate::utils::identity::treaty::Slot;
pub use delivery::FaultNotice;
use limen_treaty::model::PageRange;
pub use request::{
    RecoveryAddress, RecoveryAttempt, RecoveryDecision, RecoveryInput, RecoveryRequestId,
    RecoveryRequests,
};

/// Fixed source bindings and request/result records occupy independent
/// prepaid storage. Neither is an address reservation or a native effect.
pub(crate) struct RecoveryState {
    pub(super) sources: &'static mut [Option<Binding>],
    requests: &'static mut [request::Position],
    origins: &'static mut [Option<Origin>],
}

impl RecoveryState {
    pub(super) fn new() -> Self {
        Self {
            sources: &mut [],
            requests: &mut [],
            origins: &mut [],
        }
    }
}

/// Only the original Memo owns this position. Keeping the slot private
/// and linear ties every read and release to an exact live Memo generation.
pub(super) struct OriginSlot(Slot);

#[derive(Clone, Copy)]
struct Origin {
    slot: SlotId,
    publication: Publication,
}

impl RecoveryState {
    pub(crate) fn has_memo_origin_capacity(&self) -> bool {
        self.origins.iter().any(Option::is_none)
    }

    pub(super) fn release_origin(&mut self, slot: OriginSlot) {
        self.origins[slot.0.index()]
            .take()
            .expect("retained Memo origin");
    }
}

impl super::State {
    fn bind_origin(&mut self, memo: super::MemoId, input: RecoveryInput) {
        let owner = self.address.memos.original_mut(memo).expect("new Memo");
        assert!(owner.origin.is_none());
        let (index, slot) = self
            .recovery
            .origins
            .iter_mut()
            .enumerate()
            .find(|(_, slot)| slot.is_none())
            .expect("prepaid Memo origin");
        *slot = Some(Origin {
            slot: input.held.slot,
            publication: input.publication,
        });
        owner.origin = Some(OriginSlot(Slot::new(index).expect("prepaid origin")));
    }

    /// The original Span fixes both the Flat and the page offset for this
    /// Memo. Keep the exact Slot generation and publication across reuse of
    /// the creating request. The Flat rechecks the entire HeldAt on admission.
    pub(crate) fn content_origin(
        &self,
        memo: super::MemoId,
        source: &BoundSource,
        extent: &MappedPage,
    ) -> Option<(HeldAt, Publication)> {
        let map = self.address.memos.original(memo).ok()?;
        if map.range != extent.range {
            return None;
        }
        let slot = map.origin.as_ref()?;
        let origin = self.recovery.origins[slot.0.index()].expect("retained Memo origin");
        Some((
            HeldAt {
                flat: source.flat_id(),
                start: extent.offset,
                slot: origin.slot,
            },
            origin.publication,
        ))
    }
}

pub struct RecoveryStorage<const N: usize>([Option<Binding>; N]);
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
    ) -> Result<(Bond, MappedPage), Error> {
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
        let extent = source
            .source
            .coordinates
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
            Ok(state
                .recovery
                .sources
                .get(position)
                .ok_or(Error::Capacity)?
                .as_ref()
                .map(|r| RecoveryObservation {
                    span: r.id,
                    flat: r.bond.source.flat_id(),
                    pages: r.bond.source.coordinates.pages,
                    ceiling: r.bond.ceiling,
                }))
        })?
    }
}
