//! Select under the logical owners, issue outside their Turn, then
//! acknowledge only the original effect and view.
use super::{
    Editor, EffectPosition, Error, TableError, TranslationPhase, TurnMode, ViewId, ViewPhase,
    ViewProgress, Work, cell, rights,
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
    ) -> Result<Option<(EffectPosition, Action)>, Error> {
        if self.effects.removing(id) {
            original.remove();
        }
        let ticket = original.view().effect_position(id)?;
        let action = match original.view().phase() {
            ViewPhase::Installing => Action::Revise(Revision::Install),
            ViewPhase::Protecting => Action::Revise(Revision::Protect),
            ViewPhase::Removing => Action::Remove,
            ViewPhase::Active => {
                let effect = self.effects.retained(ticket)?;
                if effect.phase() != TranslationPhase::Active
                    || crate::basis::nest::logical_range(effect.range()) != original.range
                    || rights(effect.access()) != original.view().rights()
                {
                    return Err(Error::State);
                }
                return Ok(None);
            }
        };
        self.effects.begin_edit(ticket)?;
        Ok(Some((ticket, action)))
    }
}

impl Editor<'_, '_, '_> {
    pub(crate) unsafe fn advance_view(
        &mut self,
        id: ViewId,
        mode: TurnMode,
    ) -> Result<ViewProgress, Error> {
        if id.deck() != self.binding.deck() || self.root.installed().is_none() {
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
        let Some((ticket, action)) = self.binding.locator().with_refreshed_view(
            id,
            self.qualification,
            mode,
            |original, _| self.work.select(id, original),
        )?
        else {
            return Ok(ViewProgress::Active);
        };
        let translation = self.work.effects.editing_mut(ticket);
        let revision = match action {
            Action::Revise(revision) => revision,
            Action::Remove => {
                unsafe { self.root.remove_translation(translation, mode) }.map_err(Error::from)?;
                if translation.phase() != TranslationPhase::Removed {
                    return Ok(ViewProgress::Pending);
                }
                return self.settle_view(ticket, mode);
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
        ticket: EffectPosition,
        mode: TurnMode,
    ) -> Result<ViewProgress, Error> {
        let id = ticket.view;
        self.binding.locator().with_refreshed_view(
            id,
            self.qualification,
            mode,
            |mut original, _| {
                if original.view().effect_position(id)? != ticket {
                    return Err(Error::State);
                }
                if original.view().phase() == ViewPhase::Installing {
                    self.work.effects.complete_edit(ticket);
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
        let id = ticket.view;
        let work = &mut *self.work;
        self.binding
            .locator()
            .finish_protect(id, self.qualification, mode, move |original| {
                let translation = work.effects.retained(ticket)?;
                if original.view().effect_position(id)? != ticket
                    || original.range != crate::basis::nest::logical_range(translation.range())
                {
                    return Err(Error::State);
                }
                if translation.phase() != TranslationPhase::Active {
                    return Err(Error::Cell(cell::Error::Access));
                }
                let physical = translation.physical();
                let rights = rights(translation.access());
                Ok((physical, rights, move || work.effects.complete_edit(ticket)))
            })
    }
}

impl Editor<'_, '_, '_> {
    // Release only the original view. The last native withdrawal owns
    // the address index and any observation of the original Memo.
    fn settle_view(
        &mut self,
        ticket: EffectPosition,
        mode: TurnMode,
    ) -> Result<ViewProgress, Error> {
        let id = ticket.view;
        let translation = self.work.effects.retained(ticket)?;
        if translation.phase() != TranslationPhase::Removed {
            return Err(Error::Cell(cell::Error::Access));
        }
        let result = self.binding.locator().settle_view(
            id,
            crate::basis::nest::logical_range(translation.range()),
            Some(ticket.slot),
            translation.physical(),
            rights(translation.access()),
            mode,
        )?;
        self.work.effects.settle(ticket);
        Ok(result)
    }
}
