//! Finish retained spans, the installed Deck and its parent Nest.
use super::Custody;
use crate::basis::nest::{SpanId, SpanPhase};
use crate::{
    basis::nest::{DeckId, Error, Phase, Progress},
    utils::sync::treaty::{TurnMode, TurnWorkspace},
};
use metal::memory::mmu::table::TableProgress;
impl Custody<'_, '_> {
    pub fn finish_release_span(&mut self, id: SpanId) -> Result<(), Error> {
        if self.payload.work.has_preparation() || self.payload.root.has_pending_edit() {
            return Err(Error::Busy);
        }
        let has_source = self
            .locator()
            .state()
            .acquire(|state| Ok::<_, Error>(state.has_recovery_source(id)))??;
        if has_source {
            self.binding().settle_recovery_source(id, TurnMode::Slow)?;
        }
        let locator = self.locator();
        let authorization = locator
            .state()
            .acquire(|state| state.address().span_authorization(id))??;
        let mut space = TurnWorkspace::<3>::new();
        let mut pins = [const { None }; 1];
        let mut plan = space.plan_with_pins(&mut pins);
        plan.insert(locator.state()).expect("Nest");
        if let Some(original) = authorization {
            original.plan_retirement(&mut plan).map_err(Error::Pend)?;
        }
        plan.acquire(TurnMode::Slow, |held| {
            let state = held.access(locator.state()).expect("Nest");
            state.check_span_release(id)?;
            if let Some(original) = authorization {
                original.unregister(held).map_err(Error::Pend)?;
            }
            held.access(locator.state()).expect("Nest").settle_span(id)
        })?
    }
    pub fn begin_delete(&mut self) -> Result<(), Error> {
        let locator = self.locator();
        let mut space = TurnWorkspace::<3>::new();
        let mut plan = space.plan();
        self.execution_binding().plan(&mut plan)?;
        plan.acquire(TurnMode::Fast, |held| {
            held.access(locator.state())
                .expect("Nest")
                .nest_mut(locator.id())?
                .close();
            if !self.payload.retired {
                self.payload.source.close_peers(held)?;
            }
            Ok(())
        })?
    }
    pub fn begin_drain(&mut self) -> Result<(), Error> {
        let locator = self.locator();
        locator.state().acquire(|state| {
            state.nest_mut(locator.id())?.begin_drain()?;
            if !self.payload.retired {
                state.close_deck(self.deck())?;
            }
            Ok(())
        })?
    }
    /// End this exact Usage independently of every other native owner.
    ///
    /// # Safety
    /// End independent users and preserve the original restore path and table returns.
    pub unsafe fn advance_installed_deck_retirement(
        &mut self,
        id: DeckId,
        mode: TurnMode,
    ) -> Result<Progress, Error> {
        if id != self.deck() {
            return Err(Error::Scope);
        }
        if self.payload.retired {
            return Ok(Progress::Retired);
        }
        let binding = self.binding();
        let mut space = TurnWorkspace::<3>::new();
        let mut plan = space.plan();
        self.execution_binding().plan(&mut plan)?;
        let phase = plan.acquire(mode, |held| {
            let state = held.access(binding.state()).expect("Nest");
            self.check(state)?;
            let phase = state.begin_deck_retirement(id)?;
            self.payload.source.close_peers(held)?;
            self.payload.source.reap(binding, held)?;
            Ok::<_, Error>(phase)
        })??;
        if phase != Phase::Draining {
            return Ok(Progress::Pending);
        }
        if self.payload.root.has_pending_supply() {
            unsafe { self.advance_supply(mode) }?;
            return Ok(Progress::Pending);
        }
        if self.payload.root.has_pending_prune() {
            unsafe { self.advance_prune(mode) }?;
            return Ok(Progress::Pending);
        }
        if self.payload.work.has_preparation() {
            self.cancel_preparation(mode)?;
            return Ok(Progress::Pending);
        }
        let view = binding
            .state()
            .acquire(|state| state.deck(id).map(|deck| deck.view_head()))??;
        if let Some(view) = self.payload.work.editing_view().or(view) {
            binding.state().acquire(|state| state.remove_view(view))??;
            unsafe { self.advance_view(view, mode) }?;
            return Ok(Progress::Pending);
        }
        if unsafe { self.payload.root.advance_retirement(mode) }? == TableProgress::Pending {
            return Ok(Progress::Pending);
        }
        let mut space = TurnWorkspace::<3>::new();
        let mut plan = space.plan();
        self.execution_binding().plan(&mut plan)?;
        plan.acquire(mode, |held| {
            self.payload.source.reap(binding, held)?;
            let state = held.access(binding.state()).expect("Nest");
            let current = self.checked_deck(state)?;
            if current.has_units()
                || current.view_head().is_some()
                || current.view_count() != 0
                || state.address().has_deck_exclusions(id)
            {
                return Ok(Progress::Pending);
            }
            let Some(source_slot) = state.sole_link(id, self.payload.source.id)? else {
                return Ok(Progress::Pending);
            };
            state.detach_link(source_slot, self.payload.source.id);
            state
                .finish_deck_custody(id, self.position())
                .expect("closed exact native custody with no outstanding relationships");
            self.payload.source.release(held);
            self.payload.retired = true;
            Ok(Progress::Retired)
        })?
    }
    /// Advance this Usage and the Nest's bounded logical cleanup. Other native
    /// owners retain independent progress even after this one has returned.
    ///
    /// # Safety
    /// The original restore path and stopped-user obligations above apply.
    pub unsafe fn advance_retirement(&mut self) -> Result<Progress, Error> {
        let locator = self.locator();
        let work = locator.state().acquire(|state| {
            if self.payload.retired && matches!(state.nest(locator.id()), Err(Error::Gone)) {
                return Ok(None);
            }
            state.retirement_work(locator.id()).map(Some)
        })??;
        let Some((memo, span)) = work else {
            return Ok(Progress::Retired);
        };
        if !self.payload.retired {
            if self.payload.root.has_pending_supply() {
                unsafe { self.advance_supply(TurnMode::Slow) }?;
                return Ok(Progress::Pending);
            }
            if self.payload.root.has_pending_prune() {
                unsafe { self.advance_prune(TurnMode::Slow) }?;
                return Ok(Progress::Pending);
            }
            if self.payload.work.has_preparation() {
                self.cancel_preparation(TurnMode::Slow)?;
                return Ok(Progress::Pending);
            }
        }
        if let Some(memo) = memo {
            locator.slot.begin_unmap(memo)?;
        }
        if let Some((span, phase)) = span {
            match phase {
                SpanPhase::Open => {
                    self.nest().begin_release_span(span)?;
                    return Ok(Progress::Pending);
                }
                SpanPhase::Shutting
                    if !self.payload.work.has_preparation() && !self.payload.work.is_editing() =>
                {
                    self.finish_release_span(span)?;
                    return Ok(Progress::Pending);
                }
                _ => (),
            }
        }
        if !self.payload.retired {
            unsafe { self.advance_installed_deck_retirement(self.deck(), TurnMode::Slow) }?;
        }
        locator.advance_retirement()
    }
}
