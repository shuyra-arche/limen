//! Restricted source interval and exact Resident page admitted by a mapping.

use {
    limen_treaty::model::{PageOffset, PageRange},
    metal::model::ByteLength,
};

use super::{Publication, RecoveryHolding, RecoveryRole};
use crate::basis::{
    cage::consent::{RECEIPT_PINS, RECEIPT_TURNS},
    cell::Slice,
    correspondence::PageWindow,
    hold::{Error, Flat, FlatId, HeldAt, TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
    pager::Binding,
};

/// Acting source and selection grants for one immutable range of a Recoverable Flat.
/// Only the stable locator survives the caller. Copying a window neither
/// retains a registration nor grants a new role. Admission resolves the
/// original recipients again under the same Turn as the Span and page.
#[derive(Clone, Copy)]
pub struct RecoveryWindow {
    flat: FlatId,
    coordinates: PageWindow,
    source: RecoveryHolding,
    select: RecoveryHolding,
}

/// A proposed page, with no authority to map it until the joint admission.
pub struct ResidentPage<'a> {
    window: &'a RecoveryWindow,
    at: HeldAt,
    publication: Publication,
}

impl Flat {
    pub fn recovery_window(
        &self,
        pages: PageRange,
        source: RecoveryHolding,
        select: RecoveryHolding,
        mode: TurnMode,
    ) -> Result<RecoveryWindow, Error> {
        let window = RecoveryWindow {
            flat: self.id,
            coordinates: PageWindow {
                pages,
                granule: self.layout.granule,
            },
            source,
            select,
        };
        let mut workspace = TurnWorkspace::<{ RecoveryWindow::TURNS }>::new();
        let mut pins = [const { None }; RecoveryWindow::PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        window.plan(&mut plan)?;
        plan.acquire(mode, |held| window.validate(held))??;
        Ok(window)
    }
}

impl RecoveryWindow {
    pub(crate) fn coordinates(&self) -> PageWindow {
        self.coordinates
    }

    pub(crate) fn check_extent(&self, length: ByteLength) -> Result<(), Error> {
        if !self.coordinates.fits(length.get()) {
            return Err(Error::Scope);
        }
        Ok(())
    }

    pub fn page(&self, at: HeldAt, publication: Publication) -> ResidentPage<'_> {
        ResidentPage {
            window: self,
            at,
            publication,
        }
    }
}

impl ResidentPage<'_> {
    pub(crate) fn coordinates(&self) -> PageWindow {
        self.window.coordinates()
    }

    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.window.plan(plan)
    }

    /// Compare the caller's complete original key in constant time. This
    /// detects conflicting input before admission. It checks no authority.
    pub(crate) fn matches(
        &self,
        held: &mut TurnAccess<'_>,
        page: PageOffset,
        slice: Slice,
    ) -> Result<bool, Error> {
        if self.at.start != page {
            return Ok(false);
        }
        match self.window.page_range(page, slice).and_then(|range| {
            self.window
                .check_publication(held, range, slice, self.at, self.publication)
        }) {
            Ok(()) => Ok(true),
            Err(Error::Gone | Error::Scope) => Ok(false),
            Err(e) => Err(e),
        }
    }

    pub(crate) fn validate_page(
        &self,
        held: &mut TurnAccess<'_>,
        page: PageOffset,
        slice: Slice,
    ) -> Result<(), Error> {
        self.window
            .check_resident(held, page, slice, self.at, self.publication)
    }
}

impl Flat {
    pub(in crate::basis) fn inspect_binding<R>(
        &self,
        inspect: impl FnOnce(Option<&Binding>) -> R,
    ) -> Result<R, Error> {
        self.id.storage().state.acquire(|state| {
            state.check_instance(self.id)?;
            Ok(inspect(state.source()?.binding.as_ref()))
        })?
    }
}

impl RecoveryWindow {
    // Flat and two independently admitted founding roles. The Turn removes
    // duplicate physical locks; each role still pays for its actual Node.
    pub(crate) const TURNS: usize = 1 + 2 * RECEIPT_TURNS;
    pub(crate) const PINS: usize = 2 * RECEIPT_PINS;

    fn locked<'a>(
        &self,
        held: &'a mut TurnAccess<'_>,
    ) -> Result<&'a mut super::super::State, Error> {
        let state = held
            .access(&self.flat.storage().state)
            .ok_or(Error::Scope)?;
        state.check_instance(self.flat)?;
        Ok(state)
    }

    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        plan.insert(&self.flat.storage().state)
            .map_err(|_| Error::Capacity)?;
        self.source.plan(plan)?;
        Ok(self.select.plan(plan)?)
    }

    pub(crate) fn validate(&self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let state = self.locked(held)?;
        state.check_open()?;
        let issue = state.source()?.issue;
        for (grant, role) in [
            (&self.source, RecoveryRole::RecoverySource),
            (&self.select, RecoveryRole::Select),
        ] {
            role.check(held, grant, issue, self.flat, self.coordinates.pages)?;
        }
        Ok(())
    }

    pub(in crate::basis) fn binding<'a>(
        &self,
        held: &'a mut TurnAccess<'_>,
    ) -> Result<Option<&'a Binding>, Error> {
        Ok(self.locked(held)?.source()?.binding.as_ref())
    }

    // Only the Pager can supply a Binding. Never expose a mutable position
    // whose occupant could be taken or exchanged without naming it.
    pub(in crate::basis) fn attach(&self, held: &mut TurnAccess<'_>, binding: Binding) {
        let source = self
            .locked(held)
            .expect("preflighted Flat")
            .source_mut()
            .expect("original source");
        assert!(source.binding.is_none());
        source.binding = Some(binding);
    }

    pub(in crate::basis) fn detach(&self, held: &mut TurnAccess<'_>, original: Binding) {
        let source = self
            .locked(held)
            .expect("checked Flat")
            .source_mut()
            .expect("original source");
        assert!(source.binding.as_ref() == Some(&original));
        source.binding = None;
    }

    pub(in crate::basis) fn prepare_roles(
        &self,
        held: &mut TurnAccess<'_>,
        target: crate::basis::pend::UseTarget,
    ) -> Result<[crate::basis::pend::PreparedUse; 2], Error> {
        Ok([
            self.source.prepare_use(held, target)?,
            self.select.prepare_use(held, target)?,
        ])
    }

    pub(crate) fn flat_id(&self) -> FlatId {
        self.flat
    }

    fn page_range(&self, page: PageOffset, slice: Slice) -> Result<PageRange, Error> {
        let range = page
            .range(limen_treaty::model::PageCount::new(1))
            .ok_or(Error::Scope)?;
        if !self.coordinates.pages.covers(range)
            || slice.bytes.start().get() != 0
            || slice.bytes.length().get() != self.coordinates.granule.get()
        {
            return Err(Error::Scope);
        }
        Ok(range)
    }

    /// A retained View pins its original Cell and bytes. A Recoverable
    /// Slot cannot transfer, change publication or leave until that access
    /// drains. Look up the exact page under the original Flat Turn. This
    /// observation alone admits no new work.
    pub(crate) fn observe_resident(
        &self,
        held: &mut TurnAccess<'_>,
        page: PageOffset,
        slice: Slice,
    ) -> Result<(), Error> {
        let range = self.page_range(page, slice)?;
        let (at, slot) = self.locked(held)?.covering(page).ok_or(Error::Gone)?;
        if slot.cell.id() != slice.cell
            || slot.range != range
            || slot.publication(at.flat()).is_none()
        {
            return Err(Error::Scope);
        }
        Ok(())
    }

    pub(crate) fn check_resident(
        &self,
        held: &mut TurnAccess<'_>,
        page: PageOffset,
        slice: Slice,
        at: HeldAt,
        publication: Publication,
    ) -> Result<(), Error> {
        let range = self.page_range(page, slice)?;
        if at.start != page {
            return Err(Error::Scope);
        }
        self.validate(held)?;
        self.check_publication(held, range, slice, at, publication)
    }

    fn check_publication(
        &self,
        held: &mut TurnAccess<'_>,
        range: PageRange,
        slice: Slice,
        at: HeldAt,
        publication: Publication,
    ) -> Result<(), Error> {
        let slot = self.locked(held)?.original(at)?;
        if slot.cell.id() != slice.cell
            || slot.range != range
            || slot.publication(at.flat()) != Some(publication)
        {
            return Err(Error::Scope);
        }
        Ok(())
    }

    pub(in crate::basis) fn open(&self, held: &mut TurnAccess<'_>) -> Result<bool, Error> {
        match self.validate(held) {
            Ok(()) => Ok(true),
            Err(
                Error::Shut
                | Error::Pend(
                    crate::basis::pend::Error::Revoked | crate::basis::pend::Error::Exhausted,
                ),
            ) => Ok(false),
            Err(e) => Err(e),
        }
    }
}
