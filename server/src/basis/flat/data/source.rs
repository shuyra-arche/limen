//! Restricted source interval and exact Resident page admitted by a mapping.

use {
    limen_treaty::model::{PageOffset, PageRange},
    metal::model::ByteLength,
};

use super::{Publication, RecoveryHolding, RecoveryRole, Residence};
use crate::basis::{
    cage::consent::{RECEIPT_PINS, RECEIPT_TURNS},
    cell::Slice,
    correspondence::PageWindow,
    flat::{
        Error, Flat, FlatId, FlatStorage, HeldAt, TurnAccess, TurnMode, TurnPlan, TurnWorkspace,
    },
};

/// Acting source and selection grants for one immutable range of a Recoverable Flat.
/// Only the stable locator survives the caller. Copying a window neither
/// retains a registration nor grants a new role. Admission resolves the
/// original recipients again under the same Turn as the Span and page.
#[derive(Clone, Copy)]
pub struct RecoveryWindow {
    flat: FlatId,
    slot: &'static FlatStorage,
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
            slot: self.slot,
            coordinates: PageWindow {
                pages,
                granule: self.granule,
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
    /// The original Flat owns the discoverable position even after its gate
    /// closes. One slot is prepaid in this profile for each Recoverable Flat.
    pub fn recovery_span(&self) -> Result<Option<crate::basis::nest::SpanId>, Error> {
        Ok(self
            .recovery_locator()?
            .map(crate::basis::nest::SpanLocator::span))
    }

    pub(crate) fn recovery_locator(
        &self,
    ) -> Result<Option<crate::basis::nest::SpanLocator>, Error> {
        self.slot.state.acquire(|state| {
            state.check_instance(self.id)?;
            Ok(state.source()?.span)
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
        let state = held.access(&self.slot.state).ok_or(Error::Scope)?;
        state.check_instance(self.flat)?;
        Ok(state)
    }

    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        plan.insert(&self.slot.state).map_err(|_| Error::Capacity)?;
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

    fn original<'a>(
        &self,
        held: &'a mut TurnAccess<'_>,
    ) -> Result<&'a mut Option<crate::basis::nest::SpanLocator>, Error> {
        Ok(&mut self.locked(held)?.source_mut()?.span)
    }

    pub(in crate::basis) fn check_vacant(&self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.validate(held)?;
        if self.original(held)?.is_some() {
            return Err(Error::Capacity);
        }
        Ok(())
    }

    pub(in crate::basis) fn register(
        &self,
        held: &mut TurnAccess<'_>,
        span: crate::basis::nest::SpanLocator,
        target: crate::basis::pend::UseTarget,
        span_use: &crate::basis::pend::PreparedUse,
    ) -> Result<[crate::basis::pend::RegisteredUse; 2], Error> {
        // These are distinct, independently consented roles from the same issue.
        let source = self.source.prepare_use(held, target)?;
        let select = self.select.prepare_use(held, target)?;
        crate::basis::pend::PreparedUse::check_group(
            held,
            [span_use, &source, &select].into_iter(),
        )?;
        *self.original(held).expect("preflighted Flat") = Some(span);
        Ok([source.publish(held), select.publish(held)])
    }

    pub(in crate::basis) fn check_bound(
        &self,
        held: &mut TurnAccess<'_>,
        nest: &crate::basis::nest::NestStorage,
        span: crate::basis::nest::SpanId,
    ) -> Result<(), Error> {
        if self
            .original(held)?
            .is_none_or(|original| !original.matches(nest, span))
        {
            return Err(Error::Gone);
        }
        Ok(())
    }

    pub(in crate::basis) fn unregister(
        &self,
        held: &mut TurnAccess<'_>,
        nest: &crate::basis::nest::NestStorage,
        span: crate::basis::nest::SpanId,
        registrations: [crate::basis::pend::Registration; 2],
    ) -> Result<(), Error> {
        self.check_bound(held, nest, span)?;
        for original in registrations {
            if !original.registered(held)? {
                return Err(Error::Gone);
            }
        }
        for original in registrations {
            original
                .unregister(held)
                .expect("original source registration");
        }
        *self.original(held).expect("checked Flat") = None;
        Ok(())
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
    /// Slot cannot transfer, change publication or leave until that Use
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
            || !matches!(slot.residence(at.flat()), Some(Residence::Resident(_)))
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
            || slot.residence(at.flat()) != Some(Residence::Resident(publication))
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
