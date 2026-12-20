//! Complete this original tree's obligations before releasing its logical custody.
use super::Custody;
use crate::basis::mapping::{DeckId, Error, Phase, Progress};
use {crate::utils::sync::treaty::TurnMode, metal::memory::mmu::table::TableProgress};

impl Custody {
    /// Advance only the exact Deck whose material this owner retains.
    /// Source owners independently drain their accepted commands and bindings.
    pub fn advance_deck_retirement(
        &mut self,
        deck: DeckId,
        mode: TurnMode,
    ) -> Result<Progress, Error> {
        if deck != self.deck() {
            return Err(Error::Scope);
        }
        let binding = self.locator();
        let phase = binding.state().acquire(|state| {
            self.check(state)?;
            state.begin_deck_retirement(deck)
        })??;
        if phase != Phase::Draining {
            return Ok(Progress::Pending);
        }
        if self.payload.native.binding().is_some() {
            return Ok(Progress::Pending);
        }
        if let Some(view) = self.payload.effects.only().original() {
            self.advance_view(view, mode)?;
            return Ok(Progress::Pending);
        }
        if unsafe { self.payload.native.retire(mode) }.map_err(Error::Table)?
            == TableProgress::Pending
        {
            return Ok(Progress::Pending);
        }
        // The completed retirement remains in this payload while acquiring
        // the original Nest. A failed acquisition cannot lose its return duty.
        binding.state().acquire(|state| {
            self.check(state)?;
            state.finish_deck_custody(deck, self.position())?;
            Ok::<_, Error>(())
        })??;
        self.payload.retired = true;
        Ok(Progress::Retired)
    }
}
