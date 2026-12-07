//! Restricted source interval and exact Resident page admitted by a mapping.

use limen_treaty::model::{ByteLength, ByteRange, PageCount, PageOffset, PageRange, PageSize};

use super::{ContentDisposition, ContentPublication, RecoveryHolding, RecoveryRole};
use crate::basis::{
    cage::consent::{RECEIPT_PINS, RECEIPT_TURNS},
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
        let mut workspace = TurnWorkspace::<{ BoundSource::TURNS }>::new();
        let mut pins = [const { None }; BoundSource::PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        window.plan(&mut plan)?;
        plan.acquire(mode, |held| window.validate(held))??;
        Ok(window)
    }
}

impl RecoveryWindow<'_> {
    pub(in crate::basis) fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        plan.insert(&self.flat.slot.state)
            .map_err(|_| Error::Capacity)?;
        self.source.plan(plan)?;
        Ok(self.select.plan(plan)?)
    }

    pub(in crate::basis) fn validate(&self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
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
    pub(crate) fn granule(&self) -> PageSize {
        self.window.flat.granule
    }

    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.window.plan(plan)
    }

    pub(crate) fn validate(
        &self,
        held: &mut TurnAccess<'_>,
        extent: ByteLength,
        target: ByteRange,
        region: CellRegion,
    ) -> Result<(), Error> {
        let window = self.window;
        let size = window.flat.granule.get();
        let offset = target.start().get();
        if target.end().get() > extent.get()
            || window.pages.length().get().checked_mul(size) != Some(extent.get())
            || !offset.is_multiple_of(size)
            || target.length().get() != size
        {
            return Err(Error::Scope);
        }
        let page = window
            .pages
            .start()
            .advance(PageCount::new(offset / size))
            .ok_or(Error::Scope)?;
        self.validate_page(held, page, region)
    }

    fn validate_page(
        &self,
        held: &mut TurnAccess<'_>,
        page: PageOffset,
        region: CellRegion,
    ) -> Result<(), Error> {
        let window = self.window;
        let size = window.flat.granule.get();
        let page_range = page.range(PageCount::new(1)).ok_or(Error::Scope)?;
        if !window.pages.covers(page_range)
            || self.at.start != page
            || region.bytes.start().get() != 0
            || region.bytes.length().get() != size
        {
            return Err(Error::Scope);
        }
        window.validate(held)?;
        let state = window.flat.locked(held)?;
        let holding = state.original(self.at)?;
        if holding.cell.id() != region.cell
            || holding.range != page_range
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

/// Immutable participants retained by one Recoverable Span. Copying this
/// record conveys no new role or ability to publish a replacement source.
#[derive(Clone, Copy)]
pub(crate) struct BoundSource {
    flat: crate::basis::flat::FlatId,
    slot: &'static crate::basis::flat::FlatSlot,
    extent: PageCount,
    granule: limen_treaty::model::PageSize,
    pages: PageRange,
    source: RecoveryHolding,
    select: RecoveryHolding,
}

impl RecoveryWindow<'_> {
    pub(crate) fn granule(&self) -> PageSize {
        self.flat.granule
    }

    pub(crate) fn for_extent(&self, length: ByteLength) -> Result<BoundSource, Error> {
        let granule = self.flat.granule;
        if self.pages.length().get().checked_mul(granule.get()) != Some(length.get()) {
            return Err(Error::Scope);
        }
        Ok(BoundSource {
            flat: self.flat.id,
            slot: self.flat.slot,
            extent: self.flat.pages,
            granule,
            pages: self.pages,
            source: self.source,
            select: self.select,
        })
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
            Ok(state.recovery_contract()?.span)
        })?
    }
}

impl BoundSource {
    // Flat and two independently admitted founding roles. The Turn removes
    // duplicate physical locks; each role still pays for its actual Node.
    pub(crate) const TURNS: usize = 1 + 2 * RECEIPT_TURNS;
    pub(crate) const PINS: usize = 2 * RECEIPT_PINS;

    fn flat(&self) -> Flat {
        Flat {
            id: self.flat,
            pages: self.extent,
            granule: self.granule,
            slot: self.slot,
        }
    }
    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        plan.insert(&self.slot.state).map_err(|_| Error::Capacity)?;
        self.source.plan(plan)?;
        Ok(self.select.plan(plan)?)
    }
    pub(in crate::basis) fn validate(&self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let flat = self.flat();
        RecoveryWindow {
            flat: &flat,
            pages: self.pages,
            source: self.source,
            select: self.select,
        }
        .validate(held)
    }
    fn original<'a>(
        &self,
        held: &'a mut TurnAccess<'_>,
    ) -> Result<&'a mut Option<crate::basis::nest::SpanLocator>, Error> {
        let state = held.access(&self.slot.state).ok_or(Error::Scope)?;
        state.check_instance(self.flat)?;
        Ok(&mut state.recovery_contract_mut()?.span)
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
        nest: &crate::basis::nest::Nest,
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
        nest: &crate::basis::nest::Nest,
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

    pub fn flat_id(&self) -> crate::basis::flat::FlatId {
        self.flat
    }
    pub fn pages(&self) -> PageRange {
        self.pages
    }
}

impl BoundSource {
    pub(crate) fn granule(&self) -> PageSize {
        self.granule
    }

    pub(crate) fn check_resident(
        &self,
        held: &mut TurnAccess<'_>,
        page: PageOffset,
        region: CellRegion,
        at: HeldAt,
        publication: ContentPublication,
    ) -> Result<(), Error> {
        let flat = self.flat();
        RecoveryWindow {
            flat: &flat,
            pages: self.pages,
            source: self.source,
            select: self.select,
        }
        .page(at, publication)
        .validate_page(held, page, region)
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
