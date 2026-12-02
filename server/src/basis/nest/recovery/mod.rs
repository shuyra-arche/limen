//! Fixed recovery sources. Ordinary address reservations need no source slot.
#[cfg(target_arch = "riscv64")]
pub mod delivery;
#[cfg(target_arch = "riscv64")]
mod fault;
pub(super) mod publication;
pub(super) mod request;
use super::{CpuWorker, Error, Nest, NestId, NestReserve, Phase, SpanId, SpanPhase};
use crate::{
    basis::{
        cell::Rights,
        flat::{BoundSource, FlatId, RecoveryWindow},
        pend::{self, HOLDING_TURNS, HoldingAccess},
    },
    metal::sync::treaty::{TurnMode, TurnWorkspace},
};
#[cfg(target_arch = "riscv64")]
pub use delivery::FaultNotice;
#[cfg(target_arch = "riscv64")]
pub(crate) use fault::FaultTarget;
use limen_treaty::model::{ByteLength, NestAddress, NestRange, PageCount, PageOffset, PageRange};
pub use request::{
    RecoveryAddress, RecoveryAttempt, RecoveryDecision, RecoveryInput, RecoveryRequestId,
    RecoveryRequests,
};

#[derive(Clone, Copy)]
pub(super) struct Recovery {
    #[cfg(target_arch = "riscv64")]
    pub(super) route: Option<delivery::route::FaultRoute>,
    pub(super) id: SpanId,
    pub(super) source: BoundSource,
    pub(super) ceiling: Rights,
}

/// A checked logical content unit and its page in the bound Flat window.
#[derive(Eq, PartialEq)]
pub(in crate::basis::nest) struct RecoveryExtent {
    pub(in crate::basis::nest) range: NestRange,
    pub(in crate::basis::nest) offset: PageOffset,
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
            .advance(ByteLength::new(byte_offset))
            .and_then(|first| first.range(ByteLength::new(granule)))
            .filter(|range| span.covers(*range))
            .ok_or(Error::Scope)?;
        let offset = pages
            .start()
            .advance(PageCount::new(page))
            .filter(|offset| pages.contains(*offset))
            .ok_or(Error::Scope)?;
        Ok(Self { range, offset })
    }
}

pub struct RecoveryStorage<const N: usize>([Option<Recovery>; N]);
impl<const N: usize> RecoveryStorage<N> {
    pub const fn new() -> Self {
        Self([None; N])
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
        if state.generation.is_some() || !state.recovery.is_empty() {
            return Err(Error::State);
        }
        state.recovery = &mut storage.0;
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
                .get(position)
                .ok_or(Error::Capacity)?
                .map(|r| RecoveryObservation {
                    span: r.id,
                    flat: r.source.flat_id(),
                    pages: r.source.pages(),
                    ceiling: r.ceiling,
                }))
        })?
    }
}

enum SourceExit {
    Released,
    Cancel(RecoveryAttempt),
    #[cfg(target_arch = "riscv64")]
    DetachRoute,
}

impl CpuWorker<'_, '_> {
    /// Jointly publish the previously qualified range, its two live Flat roles
    /// and its original Nest reservation branch. The creator can then leave.
    pub fn reserve_recoverable_span(
        &mut self,
        range: NestRange,
        grant: HoldingAccess<NestReserve>,
        window: &RecoveryWindow<'_>,
        ceiling: Rights,
        mode: TurnMode,
    ) -> Result<SpanId, Error> {
        if !matches!(
            ceiling,
            Rights::READ | Rights::READ_WRITE | Rights::READ_EXECUTE
        ) {
            return Err(Error::Scope);
        }
        self.check_span_reservation(range)?;
        if window.granule().get() != super::PAGE_BYTES
            || !range.start().get().is_multiple_of(window.granule().get())
        {
            return Err(Error::Scope);
        }
        let source = window.for_extent(range.length()).map_err(Error::Flat)?;
        let mut space = TurnWorkspace::<{ 4 + HOLDING_TURNS }>::new();
        let mut plan = space.plan();
        self.plan_span_reservation(&mut plan);
        grant.plan(&mut plan).map_err(Error::Pend)?;
        source.plan(&mut plan).map_err(Error::Flat)?;
        plan.acquire(mode, |held| {
            source.preflight(held).map_err(Error::Flat)?;
            let at = held
                .access(self.locator.state())
                .expect("original Nest")
                .recovery
                .iter()
                .position(Option::is_none)
                .ok_or(Error::Capacity)?;
            let id = self.reserve_span_held(held, range, grant)?;
            source.register(held, id, NestId::use_target::<SpanId>(id.0));
            let state = held.access(self.locator.state()).expect("reserved Nest");
            state.spans.mark_recoverable(id);
            state.recovery[at] = Some(Recovery {
                #[cfg(target_arch = "riscv64")]
                route: None,
                id,
                source,
                ceiling,
            });
            Ok(id)
        })?
    }

    /// Independent source owner advances one original binding. Once the
    /// source or Span closes, its address stays reserved even after its roles
    /// and Flat slot are returned. Existing physical accesses must exit first.
    pub fn settle_recovery_source(&mut self, id: SpanId, mode: TurnMode) -> Result<(), Error> {
        let binding = self.locator;
        let (at, original) = binding.state().acquire(|state| {
            state.spans.observe(id)?;
            state
                .recovery
                .iter()
                .enumerate()
                .find_map(|(i, r)| r.filter(|r| r.id == id).map(|r| (i, r.source)))
                .ok_or(Error::Gone)
        })??;
        let mut space = TurnWorkspace::<4>::new();
        let mut plan = space.plan();
        plan.insert(binding.state()).expect("original Nest");
        original.plan(&mut plan).map_err(Error::Flat)?;
        let pending = plan.acquire(mode, |held| {
            let state = held.access(binding.state()).expect("original Nest");
            if state.recovery[at].is_none_or(|r| r.id != id) {
                return Err(Error::Gone);
            }
            let span = state.spans.observe(id)?;
            let open =
                span.phase == SpanPhase::Open && state.record(binding.id())?.phase == Phase::Open;
            if open && original.open(held).map_err(Error::Flat)? {
                return Err(Error::Busy);
            }
            let state = held.access(binding.state()).expect("original Nest");
            if let Some(attempt) = state.waiting_on(id) {
                return Ok(SourceExit::Cancel(attempt));
            }
            if state.mappings.overlaps(span.range) {
                state.close_next_source_mapping(id)?;
                return Err(Error::Busy);
            }
            #[cfg(target_arch = "riscv64")]
            if state.recovery[at].is_some_and(|r| r.route.is_some()) {
                return Ok(SourceExit::DetachRoute);
            }
            original
                .unregister(held, id, NestId::use_target::<SpanId>(id.0))
                .map_err(Error::Flat)?;
            held.access(binding.state())
                .expect("original Nest")
                .recovery[at] = None;
            Ok(SourceExit::Released)
        })??;
        match pending {
            SourceExit::Released => Ok(()),
            SourceExit::Cancel(attempt) => {
                binding.slot.cancel_recovery(attempt, mode)?;
                Err(Error::Busy)
            }
            #[cfg(target_arch = "riscv64")]
            SourceExit::DetachRoute => {
                binding.slot.remove_fault_route(id, mode)?;
                Err(Error::Busy)
            }
        }
    }
}

impl super::State {
    pub(crate) fn has_recoverable_contents(
        &mut self,
        placement: super::Placement,
    ) -> Result<bool, Error> {
        Ok(self.placement_source(placement)?.is_some())
    }

    pub(super) fn placement_source(
        &mut self,
        placement: super::Placement,
    ) -> Result<Option<Recovery>, Error> {
        match placement {
            super::Placement::Reserved(span) if self.spans.is_recoverable(span)? => {
                self.recovery_for(span).map(Some)
            }
            _ => Ok(None),
        }
    }
    pub(super) fn recovery_for(&self, id: SpanId) -> Result<Recovery, Error> {
        self.recovery
            .iter()
            .flatten()
            .find(|r| r.id == id)
            .copied()
            .ok_or(Error::Shut)
    }
    pub(super) fn check_recovery_address(
        &mut self,
        terms: RecoveryAddress,
    ) -> Result<Recovery, Error> {
        self.checked_recovery_extent(terms)
            .map(|(source, _)| source)
    }

    pub(super) fn checked_recovery_extent(
        &mut self,
        terms: RecoveryAddress,
    ) -> Result<(Recovery, RecoveryExtent), Error> {
        let nest = terms.context.nest();
        if terms.span.0.scope() != nest {
            return Err(Error::Scope);
        }
        if self.record(nest)?.phase != Phase::Open
            || self.context_phase(terms.context)? != Phase::Open
        {
            return Err(Error::Shut);
        }
        let span = self.spans.observe(terms.span)?;
        if span.phase != SpanPhase::Open {
            return Err(Error::Shut);
        }
        let source = self.recovery_for(terms.span)?;
        if !source.ceiling.covers(terms.access) {
            return Err(Error::Scope);
        }
        let extent = RecoveryExtent::resolve(span.range, terms.address, source.source)?;
        Ok((source, extent))
    }
}
