//! Exact recoverable source of a Span, from binding to final return.
use super::super::{DeckId, Error, NestId, NestReserve, Phase, SpanId, SpanPhase};
use super::{RecoveryAttempt, delivery};
use crate::{
    basis::{
        hold::{FlatId, RecoveryWindow},
        material::Rights,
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
    pub(super) route: Option<delivery::route::FaultRoute<pend::RegisteredUse>>,
    pub(super) source: RecoveryWindow,
    pub(super) draining: bool,
    pub(super) ceiling: Rights,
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
        Some(position) if position == deck.local() => Ok(Privilege::User),
        Some(_) => Err(Error::Scope),
    }
}

enum SourceExit {
    Released,
    Cancel(RecoveryAttempt),
    DetachRoute,
}

impl DeckId {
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
            .pager
            .sources
            .vacant()
            .ok_or(Error::Capacity)?;
        self.reserve_span_with(held, range, grant, |held, id, span| {
            let grants = source.register(held, id, span).map_err(Error::Flat)?;
            let state = held.access(self.state()).expect("reserved Nest");
            state.pager.sources.insert(
                at,
                Bond {
                    span: id.local().slot(),
                    grants,
                    route: None,
                    draining: false,
                    source,
                    ceiling,
                    user_deck: (privilege == Privilege::User).then(|| self.local()),
                },
            );
            Ok(Some(at))
        })
    }

    pub(crate) fn settle_recovery_source(&self, id: SpanId, mode: TurnMode) -> Result<(), Error> {
        if id.nest() != self.nest() {
            return Err(Error::Gone);
        }
        id.settle_source(None, mode)
    }
}

impl SpanId {
    /// Either end can progress the original binding without borrowing a
    /// Deck or native custody from the other end. The joint Turn checks
    /// the entire issued key and both sides of the retained relationship.
    pub(crate) fn settle_source(
        self,
        expected_flat: Option<FlatId>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let id = self;
        let owner = id.nest();
        let binding = owner.storage().locate(owner);
        let (at, original) = binding.state().acquire(|state| {
            let at = state.recovery_position(id).map_err(|_| Error::Gone)?;
            let source = state.pager.sources[at].source;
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
            let draining = state.pager.sources[at].draining;
            original
                .check_bound(held, binding.slot, id)
                .map_err(Error::Flat)?;
            if open && !draining && original.open(held).map_err(Error::Flat)? {
                return Err(Error::Busy);
            }
            let state = held.access(binding.state()).expect("original Nest");
            if let Some(attempt) = state.pager.waiting_on(id) {
                return Ok(SourceExit::Cancel(attempt));
            }
            if let Some(memo) = state.next_span_memo(id)? {
                state.close_memo(memo)?;
                return Err(Error::Busy);
            }
            let source = &state.pager.sources[at];
            if source.route.is_some() {
                return Ok(SourceExit::DetachRoute);
            }
            let grants = source.grants.each_ref().map(pend::RegisteredUse::locator);
            original
                .unregister(held, binding.slot, id, grants)
                .map_err(Error::Flat)?;
            let state = held.access(binding.state()).expect("original Nest");
            let source = state.pager.sources.remove(at);
            for owner in source.grants {
                owner.release(held);
            }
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

impl super::super::State {
    pub(in crate::basis::mapping) fn drain_recovery_source(
        &mut self,
        span: SpanId,
        grant: pend::Registration,
    ) -> Result<(), Error> {
        let at = self.recovery_position(span).map_err(|_| Error::Scope)?;
        let source = &mut self.pager.sources[at];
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

    /// A predicate only needs a borrow. Copy the source window only
    /// when an operation must plan a second Turn after this one ends.
    pub(in crate::basis::mapping) fn placement_source(
        &self,
        placement: Option<super::SpanId>,
    ) -> Result<Option<&RecoveryWindow>, Error> {
        match placement {
            Some(span) if self.requires_source(span)? => {
                self.recovery_for(span).map(|bond| Some(&bond.source))
            }
            _ => Ok(None),
        }
    }

    /// Founding joins a Unit to a User recovery source. Its caller
    /// supplies the protected Deck and Span, never a claimed privilege.
    pub(crate) fn check_user_recovery(&self, span: SpanId, deck: DeckId) -> Result<(), Error> {
        let (_, privilege) = self
            .projection_source(Some(span), deck)?
            .ok_or(Error::Scope)?;
        if self.span_observation(span)?.phase != SpanPhase::Open || privilege != Privilege::User {
            return Err(Error::Scope);
        }
        Ok(())
    }

    pub(super) fn projection_source(
        &self,
        placement: Option<SpanId>,
        deck: DeckId,
    ) -> Result<Option<(RecoveryWindow, Privilege)>, Error> {
        let Some(span) = placement else {
            return Ok(None);
        };
        if !self.requires_source(span)? {
            return Ok(None);
        }
        let (source, privilege) = self.source_for_deck(span, deck)?;
        Ok(Some((source.source, privilege)))
    }

    pub(in crate::basis::mapping) fn source_privilege(
        &self,
        span: SpanId,
        deck: DeckId,
    ) -> Result<Privilege, Error> {
        self.source_for_deck(span, deck)
            .map(|(_, privilege)| privilege)
    }

    pub(super) fn source_for_deck(
        &self,
        span: SpanId,
        deck: DeckId,
    ) -> Result<(&Bond, Privilege), Error> {
        let source = self.recovery_for(span)?;
        let privilege = visibility(source.user_deck, span.nest(), deck)?;
        Ok((source, privilege))
    }

    pub(super) fn recovery_position(&self, id: SpanId) -> Result<Slot, Error> {
        // Check the full Span generation first. A live Bond prevents its
        // Span from leaving, but its slot may later serve a different Span.
        let at = self.span_source(id)?.ok_or(Error::Shut)?;
        self.pager
            .sources
            .at(at)
            .filter(|source| source.span == id.local().slot())
            .map(|_| at)
            .ok_or(Error::Shut)
    }

    pub(crate) fn has_recovery_source(&self, id: SpanId) -> bool {
        self.recovery_position(id).is_ok()
    }

    pub(super) fn recovery_mut(&mut self, id: SpanId) -> Result<&mut Bond, Error> {
        let at = self.recovery_position(id).map_err(|_| Error::Gone)?;
        Ok(&mut self.pager.sources[at])
    }

    pub(super) fn recovery_for(&self, id: SpanId) -> Result<&Bond, Error> {
        let at = self.recovery_position(id).map_err(|_| Error::Shut)?;
        Ok(&self.pager.sources[at])
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/mapping/pager/bond.rs"]
mod tests;
