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
    utils::{
        identity::treaty::{Key, Slot},
        sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
    },
};

use limen_treaty::model::NestRange;
use metal::memory::mmu::treaty::Privilege;

/// The original Span cannot leave while bound. Its position is sufficient
/// to resolve the reverse edge under the Nest Turn. The roles are linear.
pub struct Bond {
    pub(super) span: Slot,
    grants: [pend::RegisteredUse; 2],
    pub(super) route: Option<delivery::route::FaultRoute>,
    pub(crate) source: RecoveryWindow,
    pub(super) draining: bool,
    pub(crate) ceiling: Rights,
    // The Span keeps the Nest alive. A User Deck can leave and be
    // replaced first, so keep its entire local key, including generation.
    user_deck: Option<Key<()>>,
}

/// A Kernel source can be projected within its Nest. Only the Deck
/// appointed at reservation can admit User mappings of this source.
fn visibility(user: Option<Key<()>>, parent: NestId, deck: DeckId) -> Result<Privilege, Error> {
    if parent != deck.nest() {
        return Err(Error::Scope);
    }
    match user {
        None => Ok(Privilege::Kernel),
        Some(position) if position == deck.directory_position() => Ok(Privilege::User),
        Some(_) => Err(Error::Scope),
    }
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
        privilege: Privilege,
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
            .vacant()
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
        state.bind_source(id, at);
        state.recovery.sources.insert(
            at,
            Bond {
                span: id.0.slot(),
                grants,
                route: None,
                draining: false,
                source,
                ceiling,
                user_deck: (privilege == Privilege::User).then(|| self.deck().directory_position()),
            },
        );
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
            let source = state.recovery.sources[at].source;
            if expected_flat.is_some_and(|flat| flat != source.flat_id()) {
                return Err(Error::Gone);
            }
            Ok::<_, Error>((at, source))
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
            let span = state.span_observation(id)?;
            let open =
                span.phase == SpanPhase::Open && state.nest(binding.id())?.phase == Phase::Living;
            let draining = state.recovery.sources[at].draining;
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
            if state.memos.conflict(span.range).is_some() {
                state.close_next_source_memo(id)?;
                return Err(Error::Busy);
            }
            let source = &state.recovery.sources[at];
            if source.route.is_some() {
                return Ok(SourceExit::DetachRoute);
            }
            let grants = source.grants.each_ref().map(pend::RegisteredUse::locator);
            original
                .unregister(held, self.nest, id, grants)
                .map_err(Error::Flat)?;
            let state = held.access(binding.state()).expect("original Nest");
            state.withdraw_source(id, at);
            state.recovery.sources.remove(at);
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
        let source = &mut self.recovery.sources[at];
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
        &self,
        placement: Option<super::SpanId>,
    ) -> Result<bool, Error> {
        Ok(self.placement_source(placement)?.is_some())
    }

    pub(crate) fn placement_source(
        &self,
        placement: Option<super::SpanId>,
    ) -> Result<Option<&Bond>, Error> {
        match placement {
            Some(span) if self.recoverable_span(span)? => self.recovery_for(span).map(Some),
            _ => Ok(None),
        }
    }

    pub(crate) fn projection_source(
        &self,
        placement: Option<SpanId>,
        deck: DeckId,
    ) -> Result<Option<(RecoveryWindow, Privilege)>, Error> {
        let Some(span) = placement else {
            return Ok(None);
        };
        if !self.recoverable_span(span)? {
            return Ok(None);
        }
        let (source, privilege) = self.source_for_deck(span, deck)?;
        Ok(Some((source.source, privilege)))
    }

    pub(super) fn source_for_deck(
        &self,
        span: SpanId,
        deck: DeckId,
    ) -> Result<(&Bond, Privilege), Error> {
        let source = self.recovery_for(span)?;
        let privilege = visibility(source.user_deck, span.0.scope(), deck)?;
        Ok((source, privilege))
    }

    pub(super) fn recovery_position(&self, id: SpanId) -> Result<Slot, Error> {
        let Source::Bound(at) = self.span_source(id)? else {
            return Err(Error::Shut);
        };
        self.recovery
            .sources
            .at(at)
            .filter(|source| source.span == id.0.slot())
            .map(|_| at)
            .ok_or(Error::Shut)
    }

    pub(crate) fn has_recovery_source(&self, id: SpanId) -> bool {
        self.recovery_position(id).is_ok()
    }

    pub(super) fn recovery_mut(&mut self, id: SpanId) -> Result<&mut Bond, Error> {
        let at = self.recovery_position(id).map_err(|_| Error::Gone)?;
        Ok(&mut self.recovery.sources[at])
    }

    pub(super) fn recovery_for(&self, id: SpanId) -> Result<&Bond, Error> {
        let at = self.recovery_position(id).map_err(|_| Error::Shut)?;
        Ok(&self.recovery.sources[at])
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/nest/bond.rs"]
mod tests;
