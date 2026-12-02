//! Restricted source interval and exact Resident page admitted by a mapping.

use limen_treaty::model::{ByteLength, ByteRange, PageCount, PageOffset, PageRange, PageSize};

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
pub(in crate::basis) struct BoundSource {
    flat: crate::basis::flat::FlatId,
    slot: &'static crate::basis::flat::FlatSlot,
    extent: PageCount,
    granule: limen_treaty::model::PageSize,
    pages: PageRange,
    source: RecoveryHolding,
    select: RecoveryHolding,
}

impl RecoveryWindow<'_> {
    pub(in crate::basis) fn granule(&self) -> PageSize {
        self.flat.granule
    }

    pub(in crate::basis) fn for_extent(&self, length: ByteLength) -> Result<BoundSource, Error> {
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
        self.slot.state.acquire(|state| {
            state.check_instance(self.id)?;
            match &state.disposition {
                super::recoverable::Disposition::Recoverable { span, .. } => Ok(*span),
                _ => Err(Error::Scope),
            }
        })?
    }
}

impl BoundSource {
    fn flat(&self) -> Flat {
        Flat {
            id: self.flat,
            pages: self.extent,
            granule: self.granule,
            slot: self.slot,
        }
    }
    pub(in crate::basis) fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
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
    ) -> Result<&'a mut Option<crate::basis::nest::SpanId>, Error> {
        let state = held.access(&self.slot.state).ok_or(Error::Scope)?;
        state.check_instance(self.flat)?;
        match &mut state.disposition {
            super::recoverable::Disposition::Recoverable { span, .. } => Ok(span),
            _ => Err(Error::Scope),
        }
    }

    pub(in crate::basis) fn preflight(&self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.validate(held)?;
        if self.original(held)?.is_some()
            || self.source.continuous(held)?.is_some()
            || self.select.continuous(held)?.is_some()
        {
            return Err(Error::Capacity);
        }
        Ok(())
    }

    pub(in crate::basis) fn register(
        &self,
        held: &mut TurnAccess<'_>,
        span: crate::basis::nest::SpanId,
        target: crate::basis::pend::UseTarget,
    ) {
        *self.original(held).expect("preflighted Flat") = Some(span);
        *self
            .source
            .continuous(held)
            .expect("preflighted RecoverySource") = Some(target);
        *self.select.continuous(held).expect("preflighted Select") = Some(target);
    }

    pub(in crate::basis) fn unregister(
        &self,
        held: &mut TurnAccess<'_>,
        span: crate::basis::nest::SpanId,
        target: crate::basis::pend::UseTarget,
    ) -> Result<(), Error> {
        if *self.original(held)? != Some(span)
            || *self.source.continuous(held)? != Some(target)
            || *self.select.continuous(held)? != Some(target)
        {
            return Err(Error::Gone);
        }
        *self.original(held).expect("checked Flat") = None;
        *self.source.continuous(held).expect("checked source") = None;
        *self.select.continuous(held).expect("checked selection") = None;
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
    pub(in crate::basis) fn granule(&self) -> PageSize {
        self.granule
    }

    pub(in crate::basis) fn check_resident(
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
