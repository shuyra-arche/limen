//! Complete this original tree's obligations before releasing its logical custody.
use super::Custody;
use crate::basis::nest::{DeckId, Error, Phase, Progress};
use {crate::utils::sync::treaty::TurnMode, metal::memory::mmu::table::TableProgress};

impl Custody {
    /// Advance only the exact Context whose material this owner retains.
    /// Source owners independently drain their accepted commands and bindings.
    pub fn advance_context_retirement(
        &mut self,
        context: DeckId,
        mode: TurnMode,
    ) -> Result<Progress, Error> {
        if context != self.context() {
            return Err(Error::Scope);
        }
        let binding = self.locator();
        let phase = binding.state().acquire(|state| {
            self.check(state)?;
            state.begin_deck_retirement(context)
        })??;
        if phase != Phase::Draining {
            return Ok(Progress::Pending);
        }
        if self.payload.native.binding().is_some() {
            return Ok(Progress::Pending);
        }
        if let Some(projection) = self.payload.effects.only().original() {
            self.advance_projection(projection, mode)?;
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
            state.finish_deck_custody(context, self.position())?;
            Ok::<_, Error>(())
        })??;
        self.payload.retired = true;
        Ok(Progress::Retired)
    }
}
