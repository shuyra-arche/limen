//! Select under the logical owners, issue outside their Turn, then
//! acknowledge only the original effect and view.
use super::{
    Custody, Editor, Error, TranslationPhase, TurnMode, ViewId, ViewPhase, Work, material, rights,
};
use crate::basis::{
    mapping::{
        ViewProgress,
        view::{EffectPosition, ViewEdit},
    },
    material::table::TableError,
};

impl Custody<'_, '_> {
    /// Drive the actual native effect outside Nest/Cell Turns, then settle
    /// its original Memo. A Busy acknowledgement retains the work.
    ///
    /// # Safety
    /// All independent users of a removing or protecting mapping have
    /// stopped and cannot reenter the old revision. Retain the original
    /// local root, backing RAM and native control scope.
    pub unsafe fn advance_view(
        &mut self,
        id: ViewId,
        mode: TurnMode,
    ) -> Result<ViewProgress, Error> {
        unsafe { self.view_editor().advance_view(id, mode) }
    }
}

impl Work {
    // Recheck an active effect while its logical gates are held. Every
    // other phase claims the original edit before leaving the Turn.
    fn select(
        &mut self,
        id: ViewId,
        mut original: ViewEdit<'_>,
    ) -> Result<(EffectPosition, ViewPhase), Error> {
        if self.removing(id) {
            original.remove();
        }
        let ticket = original.view().effect_position(id)?;
        let phase = original.view().phase();
        if phase == ViewPhase::Active {
            let effect = self.retained(ticket)?;
            if effect.phase() != TranslationPhase::Active
                || crate::basis::nest::logical_range(effect.range()) != original.range()
                || rights(effect.access()) != original.view().rights()
            {
                return Err(Error::State);
            }
        } else {
            self.begin_edit(ticket)?;
        }
        Ok((ticket, phase))
    }
}

impl Editor<'_, '_, '_> {
    pub(crate) unsafe fn advance_view(
        &mut self,
        id: ViewId,
        mode: TurnMode,
    ) -> Result<ViewProgress, Error> {
        if id.deck() != self.binding || self.root.installed().is_none() {
            return Err(Error::Scope);
        }

        if self.root.has_pending_edit() {
            return Err(Error::Busy);
        }
        if self
            .work
            .editing_view()
            .is_some_and(|original| original != id)
        {
            return Err(Error::Busy);
        }
        let (ticket, phase) = self.binding.locator().with_refreshed_view(
            id,
            self.qualification,
            mode,
            |original, _| self.work.select(id, original),
        )?;

        // No Nest or Cell Turn covers the native step. Each translation
        // keeps its own progress across a failed logical acknowledgement.
        let step = match phase {
            ViewPhase::Active => return Ok(ViewProgress::Active),
            ViewPhase::Removing => {
                let translation = self.work.editing_mut(ticket);
                unsafe { self.root.remove_translation(translation, mode) }.map_err(Error::from)?;
                if translation.phase() != TranslationPhase::Removed {
                    return Ok(ViewProgress::Pending);
                }
                return self.settle_view(ticket, mode);
            }
            ViewPhase::Installing => unsafe {
                self.root
                    .install_translation(self.work.editing_mut(ticket), mode)
            },
            ViewPhase::Protecting => unsafe {
                self.root
                    .advance_protection(self.work.editing_mut(ticket), mode)
            },
        };
        if let Err(error) = step {
            let error = Error::from(error);
            // Contention retries this edit. Any other failure obliges the
            // next logical visit to withdraw this exact effect.
            if error
                != Error::Table(TableError::Acquire(
                    metal::memory::mmu::treaty::AcquireError::Busy,
                ))
            {
                self.work.require_removal(ticket);
            }
            return Err(error);
        }
        if self.work.retained(ticket)?.phase() != TranslationPhase::Active {
            return Ok(ViewProgress::Pending);
        }
        // Native completion alone cannot change the View. The next Turn
        // may already find a closure or an interrupted protection.
        if phase == ViewPhase::Installing {
            self.finish_install(ticket, mode)
        } else {
            self.finish_protect(ticket, mode)
        }
    }

    fn finish_install(
        &mut self,
        ticket: EffectPosition,
        mode: TurnMode,
    ) -> Result<ViewProgress, Error> {
        let (id, _) = ticket;
        self.binding.locator().with_refreshed_view(
            id,
            self.qualification,
            mode,
            |mut original, _| {
                if original.view().effect_position(id)? != ticket {
                    return Err(Error::State);
                }
                if original.view().phase() == ViewPhase::Installing {
                    self.work.complete_edit(ticket);
                    original.activate();
                    Ok(ViewProgress::Active)
                } else {
                    Ok(ViewProgress::Pending)
                }
            },
        )
    }

    fn finish_protect(
        &mut self,
        ticket: EffectPosition,
        mode: TurnMode,
    ) -> Result<ViewProgress, Error> {
        let (id, _) = ticket;
        let work = &mut *self.work;
        self.binding
            .locator()
            .finish_protect(id, self.qualification, mode, move |original| {
                let translation = work.retained(ticket)?;
                if original.view().effect_position(id)? != ticket
                    || original.range() != crate::basis::nest::logical_range(translation.range())
                {
                    return Err(Error::State);
                }
                if translation.phase() != TranslationPhase::Active {
                    return Err(Error::Cell(material::Error::Access));
                }
                let physical = translation.physical();
                let rights = rights(translation.access());
                Ok((physical, rights, move || work.complete_edit(ticket)))
            })
    }

    // Release only the original view. The last native withdrawal owns
    // the address index and any observation of the original Memo.
    fn settle_view(
        &mut self,
        ticket: EffectPosition,
        mode: TurnMode,
    ) -> Result<ViewProgress, Error> {
        let (id, local) = ticket;
        let translation = self.work.retained(ticket)?;
        if translation.phase() != TranslationPhase::Removed {
            return Err(Error::Cell(material::Error::Access));
        }
        let result = self.binding.locator().settle_view(
            id,
            crate::basis::nest::logical_range(translation.range()),
            Some(local),
            translation.physical(),
            rights(translation.access()),
            mode,
        )?;
        self.work.settle(ticket);
        Ok(result)
    }
}
