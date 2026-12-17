//! Exact recoverable source of a Span, from binding to final return.
use super::recovery::{RecoveryAttempt, delivery};
use super::span::Source;
use super::{
    DeckId, DeckLocator, Error, NestId, NestLocator, NestReserve, NestStorage, Phase, SpanId,
    SpanPhase,
};
use crate::{
    basis::{
        cell::Rights,
        flat::{FlatId, RecoveryWindow},
        pend::{self, HoldingAccess},
    },
    utils::sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
};

use limen_treaty::model::NestRange;
#[derive(Clone, Copy)]
pub(crate) struct Bond {
    pub(super) route: Option<delivery::route::FaultRoute>,
    pub(crate) source: RecoveryWindow,
    pub(super) draining: bool,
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

impl Bond {
    pub(crate) fn privilege(
        &self,
        deck: DeckId,
    ) -> Result<metal::memory::mmu::treaty::Privilege, Error> {
        use metal::memory::mmu::treaty::Privilege;

        match self.audience {
            Audience::Supervisor => Ok(Privilege::Kernel),
            Audience::User(original) if deck == original => Ok(Privilege::User),
            Audience::User(_) => Err(Error::Scope),
        }
    }
}

/// The Span owns both registrations. Admission needs only the binding,
/// while reverse discovery and retirement use this original record.
pub(super) struct Binding {
    pub(super) id: SpanId,
    pub(super) bond: Bond,
    grants: [pend::RegisteredUse; 2],
}

/// Reverse discovery of one original Span in its actual resident Nest.
#[derive(Clone, Copy)]
pub(crate) struct SpanLocator {
    nest: &'static NestStorage,
    span: SpanId,
}

impl SpanLocator {
    pub(crate) fn span(self) -> SpanId {
        self.span
    }

    pub(crate) fn matches(self, nest: &NestStorage, span: SpanId) -> bool {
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
        source: RecoveryWindow,
        ceiling: Rights,
        audience: Audience,
    ) -> Result<SpanId, Error> {
        if !matches!(
            ceiling,
            Rights::READ | Rights::READ_WRITE | Rights::READ_EXECUTE
        ) || !source.coordinates().covers(range)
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
        state.recovery.sources[at] = Some(Binding {
            id,
            grants,
            bond: Bond {
                route: None,
                draining: false,
                source,
                ceiling,
                audience,
            },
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
    /// Deck or native custody from the other end.
    pub(crate) fn settle(self, expected_flat: Option<FlatId>, mode: TurnMode) -> Result<(), Error> {
        let id = self.span;
        let binding = NestLocator::new(self.nest, id.0.scope());
        let (at, original) = binding.state().acquire(|state| {
            let at = state.recovery_position(id).map_err(|_| Error::Gone)?;
            let source = state.recovery.sources[at]
                .as_ref()
                .expect("original source");
            if expected_flat.is_some_and(|flat| flat != source.bond.source.flat_id()) {
                return Err(Error::Gone);
            }
            Ok::<_, Error>((at, source.bond.source))
        })??;
        let mut space = TurnWorkspace::<{ 1 + RecoveryWindow::TURNS }>::new();
        let mut pins = [const { None }; RecoveryWindow::PINS];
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
                span.phase == SpanPhase::Open && state.nest(binding.id())?.phase == Phase::Living;
            let draining = state.recovery.sources[at]
                .as_ref()
                .expect("original source")
                .bond
                .draining;
            original
                .check_bound(held, self.nest, id)
                .map_err(Error::Flat)?;
            if open && !draining && original.open(held).map_err(Error::Flat)? {
                return Err(Error::Busy);
            }
            let state = held.access(binding.state()).expect("original Nest");
            if let Some(attempt) = state.recovery.waiting_on(id) {
                return Ok(SourceExit::Cancel(attempt));
            }
            if state.address.memos.overlaps(span.range) {
                state.close_next_source_memo(id)?;
                return Err(Error::Busy);
            }
            if state.recovery.sources[at]
                .as_ref()
                .is_some_and(|r| r.bond.route.is_some())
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
        let at = self.recovery_position(span).map_err(|_| Error::Scope)?;
        let source = self.recovery.sources[at].as_mut().expect("original source");
        if !source
            .grants
            .iter()
            .any(|original| original.locator() == grant)
        {
            return Err(Error::Scope);
        }
        source.bond.draining = true;
        Ok(())
    }

    pub(crate) fn has_recoverable_contents(
        &self,
        placement: super::Placement,
    ) -> Result<bool, Error> {
        Ok(self.placement_source(placement)?.is_some())
    }

    pub(crate) fn placement_source(
        &self,
        placement: super::Placement,
    ) -> Result<Option<Bond>, Error> {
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

    pub(super) fn recovery_mut(&mut self, id: SpanId) -> Result<&mut Bond, Error> {
        let at = self.recovery_position(id).map_err(|_| Error::Gone)?;
        Ok(&mut self.recovery.sources[at]
            .as_mut()
            .expect("original source")
            .bond)
    }

    pub(super) fn recovery_for(&self, id: SpanId) -> Result<Bond, Error> {
        let at = self.recovery_position(id).map_err(|_| Error::Shut)?;
        Ok(self.recovery.sources[at]
            .as_ref()
            .expect("original source")
            .bond)
    }
}
