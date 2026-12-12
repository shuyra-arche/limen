//! Fixed recovery sources. Ordinary address reservations need no source slot.
pub mod delivery;
pub(crate) mod fault;
pub(super) mod publication;
pub(crate) mod request;
mod view;
use super::span::Source;
use super::{
    DeckId, DeckLocator, Error, Nest, NestId, NestLocator, NestReserve, Phase, SpanId, SpanPhase,
};
use crate::{
    basis::{
        cell::Rights,
        flat::{BoundSource, FlatId},
        pend::{self, HOLDING_TURNS, HoldingAccess},
    },
    metal::sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
};
pub use delivery::FaultNotice;
use limen_treaty::model::{NestAddress, NestRange, PageOffset, PageRange};
pub use request::{
    RecoveryAddress, RecoveryAttempt, RecoveryDecision, RecoveryInput, RecoveryRequestId,
    RecoveryRequests,
};

/// Fixed source bindings and request/result records occupy independent
/// prepaid storage. Neither is an address reservation or a native effect.
pub(super) struct RecoveryState {
    sources: &'static mut [Option<Recovery<pend::RegisteredUse>>],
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

#[derive(Clone, Copy)]
pub(crate) struct Recovery<Grant = pend::Registration> {
    pub(super) route: Option<delivery::route::FaultRoute>,
    pub(crate) id: SpanId,
    pub(crate) source: BoundSource,
    draining: bool,
    grants: [Grant; 2],
    pub(crate) ceiling: Rights,
    audience: Audience,
}

/// The Span owner, not the Pager, fixes which kind of native visibility the
/// recovered contents can acquire. A User source is local to one exact Deck.
#[derive(Clone, Copy)]
pub(crate) enum Audience {
    Supervisor,
    User(DeckId),
}

impl<Grant> Recovery<Grant> {
    pub(crate) fn privilege(
        &self,
        context: DeckId,
    ) -> Result<crate::metal::memory::mmu::treaty::Privilege, Error> {
        use crate::metal::memory::mmu::treaty::Privilege;

        match self.audience {
            Audience::Supervisor => Ok(Privilege::Kernel),
            Audience::User(original) if context == original => Ok(Privilege::User),
            Audience::User(_) => Err(Error::Scope),
        }
    }
}

impl Recovery<pend::RegisteredUse> {
    fn locator(&self) -> Recovery {
        Recovery {
            route: self.route,
            id: self.id,
            source: self.source,
            draining: self.draining,
            grants: self.grants.each_ref().map(pend::RegisteredUse::locator),
            ceiling: self.ceiling,
            audience: self.audience,
        }
    }
}

/// A checked logical content unit and its page in the bound Flat window.
#[derive(Eq, PartialEq)]
pub(crate) struct RecoveryExtent {
    pub(crate) range: NestRange,
    pub(crate) offset: PageOffset,
}

impl RecoveryExtent {
    pub(in crate::basis::nest) fn resolve(
        span: NestRange,
        address: NestAddress,
        source: BoundSource,
    ) -> Result<Self, Error> {
        let granule = source.granule().get();
        let pages = source.pages();
        let start = span.start();
        if !span.contains(address)
            || !start.get().is_multiple_of(granule)
            || pages.length().get().checked_mul(granule) != Some(span.length().get())
        {
            return Err(Error::Scope);
        }
        let displacement = address.distance(start).ok_or(Error::Scope)?.get();
        let page = displacement / granule;
        let byte_offset = page.checked_mul(granule).ok_or(Error::Scope)?;
        let range = start
            .advance(limen_treaty::model::ByteLength::new(byte_offset))
            .and_then(|first| first.range(limen_treaty::model::ByteLength::new(granule)))
            .filter(|range| span.covers(*range))
            .ok_or(Error::Scope)?;
        let offset = pages
            .start()
            .advance(limen_treaty::model::PageCount::new(page))
            .filter(|offset| pages.contains(*offset))
            .ok_or(Error::Scope)?;
        Ok(Self { range, offset })
    }
}

pub struct RecoveryStorage<const N: usize>([Option<Recovery<pend::RegisteredUse>>; N]);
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

impl Nest {
    pub fn track_recovery_sources<const N: usize>(
        &mut self,
        storage: &'static mut RecoveryStorage<N>,
    ) -> Result<(), Error> {
        if N == 0 {
            return Err(Error::Capacity);
        }
        let state = self.state.get_mut();
        if state.generation.is_some() || !state.recovery.sources.is_empty() {
            return Err(Error::State);
        }
        state.recovery.sources = &mut storage.0;
        Ok(())
    }

    pub fn recovery_source_at(
        &self,
        nest: NestId,
        position: usize,
    ) -> Result<Option<RecoveryObservation>, Error> {
        self.state.acquire(|state| {
            state.record(nest)?;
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

/// Reverse discovery of one original Span in its actual resident Nest.
#[derive(Clone, Copy)]
pub(crate) struct SpanLocator {
    nest: &'static Nest,
    span: SpanId,
}

impl SpanLocator {
    pub(crate) fn span(self) -> SpanId {
        self.span
    }

    pub(crate) fn matches(self, nest: &Nest, span: SpanId) -> bool {
        core::ptr::eq(self.nest, nest) && self.span == span
    }
}

enum SourceExit {
    Released,
    Cancel(RecoveryAttempt),
    DetachRoute,
}

impl DeckLocator {
    /// Publish the logical range and both original Flat roles under the
    /// provider's complete admission Turn.
    pub(crate) fn reserve_recoverable_span_held(
        &self,
        held: &mut TurnAccess<'_>,
        range: NestRange,
        grant: HoldingAccess<NestReserve>,
        source: BoundSource,
        ceiling: Rights,
        audience: Audience,
    ) -> Result<SpanId, Error> {
        if !matches!(
            ceiling,
            Rights::READ | Rights::READ_WRITE | Rights::READ_EXECUTE
        ) || !range.start().get().is_multiple_of(source.granule().get())
            || source
                .pages()
                .length()
                .get()
                .checked_mul(source.granule().get())
                != Some(range.length().get())
        {
            return Err(Error::Scope);
        }
        source.check_vacant(held).map_err(Error::Flat)?;
        let at = held
            .access(self.state())
            .expect("original Nest")
            .recovery
            .sources
            .iter()
            .position(Option::is_none)
            .ok_or(Error::Capacity)?;
        let (id, grants) = self.reserve_span_with(held, range, grant, |held, id, span| {
            source
                .register(
                    held,
                    SpanLocator {
                        nest: self.nest.slot,
                        span: id,
                    },
                    NestId::use_target::<SpanId>(id.0),
                    span,
                )
                .map_err(Error::Flat)
        })?;
        let state = held.access(self.state()).expect("reserved Nest");
        state.address.spans.bind_source(id, at);
        state.recovery.sources[at] = Some(Recovery {
            route: None,
            grants,
            draining: false,
            id,
            source,
            ceiling,
            audience,
        });
        Ok(id)
    }

    pub(crate) fn settle_recovery_source(&self, id: SpanId, mode: TurnMode) -> Result<(), Error> {
        if id.0.scope() != self.nest.id() {
            return Err(Error::Gone);
        }
        SpanLocator {
            nest: self.nest.slot,
            span: id,
        }
        .settle(None, mode)
    }
}

impl SpanLocator {
    /// Either end can progress the original binding without borrowing a
    /// Context or native custody from the other end.
    pub(crate) fn settle(self, expected_flat: Option<FlatId>, mode: TurnMode) -> Result<(), Error> {
        let id = self.span;
        let binding = NestLocator::new(self.nest, id.0.scope());
        let (at, original) = binding.state().acquire(|state| {
            let at = state.recovery_position(id).map_err(|_| Error::Gone)?;
            let source = state.recovery.sources[at]
                .as_ref()
                .expect("original source");
            if expected_flat.is_some_and(|flat| flat != source.source.flat_id()) {
                return Err(Error::Gone);
            }
            Ok::<_, Error>((at, source.source))
        })??;
        let mut space = TurnWorkspace::<{ 1 + BoundSource::TURNS }>::new();
        let mut pins = [const { None }; BoundSource::PINS];
        let mut plan = space.plan_with_pins(&mut pins);
        plan.insert(binding.state()).expect("original Nest");
        original.plan(&mut plan).map_err(Error::Flat)?;
        let pending = plan.acquire(mode, |held| {
            let state = held.access(binding.state()).expect("original Nest");
            if state.recovery_position(id) != Ok(at) {
                return Err(Error::Gone);
            }
            let span = state.address.spans.observe(id)?;
            let open =
                span.phase == SpanPhase::Open && state.record(binding.id())?.phase == Phase::Living;
            let draining = state.recovery.sources[at]
                .as_ref()
                .expect("original source")
                .draining;
            original
                .check_bound(held, self.nest, id)
                .map_err(Error::Flat)?;
            if open && !draining && original.open(held).map_err(Error::Flat)? {
                return Err(Error::Busy);
            }
            let state = held.access(binding.state()).expect("original Nest");
            if let Some(attempt) = state.waiting_on(id) {
                return Ok(SourceExit::Cancel(attempt));
            }
            if state.address.mappings.overlaps(span.range) {
                state.close_next_source_memo(id)?;
                return Err(Error::Busy);
            }
            if state.recovery.sources[at]
                .as_ref()
                .is_some_and(|r| r.route.is_some())
            {
                return Ok(SourceExit::DetachRoute);
            }
            let grants = state.recovery.sources[at]
                .as_ref()
                .expect("original source")
                .grants
                .each_ref()
                .map(pend::RegisteredUse::locator);
            original
                .unregister(held, self.nest, id, grants)
                .map_err(Error::Flat)?;
            let state = held.access(binding.state()).expect("original Nest");
            state.address.spans.withdraw_source(id, at);
            state.recovery.sources[at] = None;
            Ok(SourceExit::Released)
        })??;
        match pending {
            SourceExit::Released => Ok(()),
            SourceExit::Cancel(attempt) => {
                binding.slot.cancel_recovery(attempt, mode)?;
                Err(Error::Busy)
            }
            SourceExit::DetachRoute => {
                binding.slot.remove_fault_route(id, mode)?;
                Err(Error::Busy)
            }
        }
    }
}

impl super::State {
    pub(super) fn drain_recovery_source(
        &mut self,
        span: SpanId,
        grant: pend::Registration,
    ) -> Result<(), Error> {
        let source = self.recovery_mut(span).map_err(|_| Error::Scope)?;
        if !source
            .grants
            .iter()
            .any(|original| original.locator() == grant)
        {
            return Err(Error::Scope);
        }
        source.draining = true;
        Ok(())
    }

    pub(crate) fn has_recoverable_contents(
        &mut self,
        placement: super::Placement,
    ) -> Result<bool, Error> {
        Ok(self.placement_source(placement)?.is_some())
    }

    pub(crate) fn placement_source(
        &mut self,
        placement: super::Placement,
    ) -> Result<Option<Recovery>, Error> {
        match placement {
            super::Placement::Reserved(span) if self.address.spans.is_recoverable(span)? => {
                self.recovery_for(span).map(Some)
            }
            _ => Ok(None),
        }
    }
    fn recovery_position(&self, id: SpanId) -> Result<usize, Error> {
        let Source::Bound(at) = self.address.spans.source(id)? else {
            return Err(Error::Shut);
        };
        self.recovery.sources[at]
            .as_ref()
            .filter(|source| source.id == id)
            .map(|_| at)
            .ok_or(Error::Shut)
    }

    pub(crate) fn has_recovery_source(&self, id: SpanId) -> bool {
        self.recovery_position(id).is_ok()
    }

    fn recovery_mut(&mut self, id: SpanId) -> Result<&mut Recovery<pend::RegisteredUse>, Error> {
        let at = self.recovery_position(id).map_err(|_| Error::Gone)?;
        Ok(self.recovery.sources[at].as_mut().expect("original source"))
    }

    pub(super) fn recovery_for(&self, id: SpanId) -> Result<Recovery, Error> {
        let at = self.recovery_position(id).map_err(|_| Error::Shut)?;
        Ok(self.recovery.sources[at]
            .as_ref()
            .expect("original source")
            .locator())
    }

    pub(super) fn check_recovery_address(
        &mut self,
        terms: RecoveryAddress,
    ) -> Result<Recovery, Error> {
        self.checked_recovery_extent(terms)
            .map(|(source, _)| source)
    }

    pub(crate) fn checked_recovery_extent(
        &mut self,
        terms: RecoveryAddress,
    ) -> Result<(Recovery, RecoveryExtent), Error> {
        let nest = terms.context.nest();
        if terms.span.0.scope() != nest {
            return Err(Error::Scope);
        }
        if self.record(nest)?.phase != Phase::Living
            || self.deck_phase(terms.context)? != Phase::Living
        {
            return Err(Error::Shut);
        }
        let span = self.address.spans.observe(terms.span)?;
        if span.phase != SpanPhase::Open {
            return Err(Error::Shut);
        }
        let source = self.recovery_for(terms.span)?;
        source.privilege(terms.context)?;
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
