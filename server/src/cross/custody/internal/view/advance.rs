//! Select under the logical owners, issue outside their Turn, then
//! acknowledge only the original effect and projection.
use super::{
    Editor, EffectTicket, Error, TableError, TranslationPhase, TurnMode, ViewId, ViewPhase,
    ViewProgress, Work, cell, effect_ticket, rights,
};
use crate::basis::nest::view::ViewEdit;

enum Revision {
    Install,
    Protect,
}

enum Action {
    Revise(Revision),
    Remove,
}

impl Work {
    fn select(
        &mut self,
        id: ViewId,
        mut original: ViewEdit<'_>,
    ) -> Result<Option<(EffectTicket, Action)>, Error> {
        if self.effects.removing(id) {
            original.remove();
        }
        let ticket = effect_ticket(original.projection(), id)?;
        let action = match original.projection().phase() {
            ViewPhase::Installing => Action::Revise(Revision::Install),
            ViewPhase::Protecting => Action::Revise(Revision::Protect),
            ViewPhase::Removing => Action::Remove,
            ViewPhase::Active => {
                let effect = self.effect(ticket)?;
                if effect.phase() != TranslationPhase::Active
                    || crate::basis::nest::logical_range(effect.range()) != original.range
                    || rights(effect.access()) != original.projection().rights()
                {
                    return Err(Error::State);
                }
                return Ok(None);
            }
        };
        self.lease(ticket)?;
        Ok(Some((ticket, action)))
    }
}

impl Editor<'_, '_, '_> {
    pub(crate) unsafe fn advance_projection(
        &mut self,
        id: ViewId,
        mode: TurnMode,
    ) -> Result<ViewProgress, Error> {
        let result = unsafe { self.advance_step(id, mode) };
        self.work.return_pending();
        result
    }

    unsafe fn advance_step(&mut self, id: ViewId, mode: TurnMode) -> Result<ViewProgress, Error> {
        if id.context() != self.binding.context() || self.root.installed().is_none() {
            return Err(Error::Scope);
        }

        if self.root.has_pending_edit() {
            return Err(Error::Busy);
        }
        if self
            .work
            .editing_projection()
            .is_some_and(|original| original != id)
        {
            return Err(Error::Busy);
        }
        let Some((ticket, action)) = self.binding.locator().with_refreshed_view(
            id,
            self.qualification,
            mode,
            |original, _| self.work.select(id, original),
        )?
        else {
            return Ok(ViewProgress::Active);
        };
        let translation = self.work.editing_mut(ticket);
        let revision = match action {
            Action::Revise(revision) => revision,
            Action::Remove => {
                unsafe { self.root.remove_translation(translation, mode) }.map_err(Error::from)?;
                if translation.phase() != TranslationPhase::Removed {
                    return Ok(ViewProgress::Pending);
                }
                return self.settle_projection(ticket, mode);
            }
        };
        let result = match revision {
            Revision::Install => {
                unsafe { self.root.install_translation(translation, mode) }.map(|_| ())
            }
            Revision::Protect => {
                unsafe { self.root.advance_protection(translation, mode) }.map(|_| ())
            }
        };
        if let Err(error) = result {
            let error = Error::from(error);
            if error
                != Error::Table(TableError::Acquire(
                    metal::memory::mmu::treaty::AcquireError::Busy,
                ))
            {
                self.work.effects.require_removal(ticket);
            }
            return Err(error);
        }
        if translation.phase() != TranslationPhase::Active {
            return Ok(ViewProgress::Pending);
        }
        match revision {
            Revision::Install => self.finish_install(ticket, mode),
            Revision::Protect => self.finish_protect(ticket, mode),
        }
    }

    fn finish_install(
        &mut self,
        ticket: EffectTicket,
        mode: TurnMode,
    ) -> Result<ViewProgress, Error> {
        let id = ticket.projection;
        self.binding.locator().with_refreshed_view(
            id,
            self.qualification,
            mode,
            |mut original, _| {
                if effect_ticket(original.projection(), id)? != ticket {
                    return Err(Error::State);
                }
                if original.projection().phase() == ViewPhase::Installing {
                    self.work.complete();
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
        ticket: EffectTicket,
        mode: TurnMode,
    ) -> Result<ViewProgress, Error> {
        let id = ticket.projection;
        let work = &mut *self.work;
        self.binding
            .locator()
            .finish_protect(id, self.qualification, mode, move |original| {
                let translation = work.editing(ticket);
                if effect_ticket(original.projection(), id)? != ticket
                    || original.range != crate::basis::nest::logical_range(translation.range())
                {
                    return Err(Error::State);
                }
                if translation.phase() != TranslationPhase::Active {
                    return Err(Error::Cell(cell::Error::Access));
                }
                let physical = translation.physical();
                let rights = rights(translation.access());
                Ok((physical, rights, move || work.complete()))
            })
    }
}

impl Editor<'_, '_, '_> {
    // Release only the original projection. The last native withdrawal owns
    // the address index and any observation of the original Mapping.
    fn settle_projection(
        &mut self,
        ticket: EffectTicket,
        mode: TurnMode,
    ) -> Result<ViewProgress, Error> {
        let id = ticket.projection;
        let translation = self.work.editing(ticket);
        if translation.phase() != TranslationPhase::Removed {
            return Err(Error::Cell(cell::Error::Access));
        }
        let result = self.binding.locator().settle_projection(
            id,
            crate::basis::nest::logical_range(translation.range()),
            Some(ticket.slot),
            translation.physical(),
            rights(translation.access()),
            mode,
        )?;
        self.work.settle();
        Ok(result)
    }
}
