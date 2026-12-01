//! Restricted source interval and exact Resident page admitted by a CPU mapping.

use limen_treaty::model::{InternalRange, PageCount, PageRange};

use super::{ContentDisposition, ContentPublication, RecoveryHolding, RecoveryRole};
use crate::basis::{
    cell::CellRegion,
    flat::{Error, Flat, HeldAt, TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
};

/// Acting source and selection grants for one immutable range of a Recoverable Flat.
/// The original recipients keep their independent revokers.
pub struct RecoveryWindow<'flat> {
    flat: &'flat Flat,
    pages: PageRange,
    source: RecoveryHolding,
    select: RecoveryHolding,
}

/// A proposed page, with no authority to map it until the joint admission.
pub struct ResidentPage<'a> {
    window: &'a RecoveryWindow<'a>,
    at: HeldAt,
    publication: ContentPublication,
}

impl Flat {
    pub fn recovery_window(
        &self,
        pages: PageRange,
        source: RecoveryHolding,
        select: RecoveryHolding,
        mode: TurnMode,
    ) -> Result<RecoveryWindow<'_>, Error> {
        let window = RecoveryWindow {
            flat: self,
            pages,
            source,
            select,
        };
        let mut workspace = TurnWorkspace::<3>::new();
        let mut plan = workspace.plan();
        window.plan(&mut plan)?;
        plan.acquire(mode, |held| window.validate(held))??;
        Ok(window)
    }
}

impl RecoveryWindow<'_> {
    fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        plan.insert(&self.flat.slot.state)
            .map_err(|_| Error::Capacity)?;
        self.source.plan(plan)?;
        Ok(self.select.plan(plan)?)
    }

    fn validate(&self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.flat.locked(held)?.check_open()?;
        self.flat.check_recovery_role_locked(
            held,
            &self.source,
            RecoveryRole::RecoverySource,
            self.pages,
        )?;
        self.flat.check_recovery_role_locked(
            held,
            &self.select,
            RecoveryRole::Select,
            self.pages,
        )?;
        Ok(())
    }

    pub fn page(&self, at: HeldAt, publication: ContentPublication) -> ResidentPage<'_> {
        ResidentPage {
            window: self,
            at,
            publication,
        }
    }
}

impl ResidentPage<'_> {
    pub(in crate::basis) fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.window.plan(plan)
    }

    pub(in crate::basis) fn validate(
        &self,
        held: &mut TurnAccess<'_>,
        span: InternalRange,
        target: InternalRange,
        region: CellRegion,
    ) -> Result<(), Error> {
        let window = self.window;
        let size = window.flat.granule.get();
        let offset = target
            .start()
            .distance(span.start())
            .ok_or(Error::Scope)?
            .get();
        if !span.covers(target)
            || !span.start().get().is_multiple_of(size)
            || !span.length().get().is_multiple_of(size)
            || span.length().get() / size != window.pages.length().get()
            || !offset.is_multiple_of(size)
            || target.length().get() != size
            || region.bytes.start().get() != 0
            || region.bytes.length().get() != size
        {
            return Err(Error::Scope);
        }
        let page = window
            .pages
            .start()
            .advance(PageCount::new(offset / size))
            .ok_or(Error::Scope)?;
        if self.at.start != page {
            return Err(Error::Scope);
        }
        window.validate(held)?;
        let state = window.flat.locked(held)?;
        let holding = state.original(self.at)?;
        if holding.cell.id() != region.cell
            || holding.range != page.range(PageCount::new(1)).ok_or(Error::Scope)?
            || holding
                .content
                .as_ref()
                .map(|content| content.disposition())
                != Some(ContentDisposition::Resident(self.publication))
        {
            return Err(Error::Scope);
        }
        Ok(())
    }
}
