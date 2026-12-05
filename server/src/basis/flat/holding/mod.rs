//! Original Holding lookup, joint protection and ordinary disposition.

use core::ptr;

use limen_treaty::model::{ByteRange, PageOffset, PageRange, PhysicalRange};

use super::{
    Error, Flat, FlatId, FlatPermit, FlatRight, HoldingOperation, HoldingRequestId, HoldingResult,
    TurnAccess, TurnMode, TurnPlan, TurnWorkspace, content::ContentHolding,
    maintenance::MaintenanceBinding,
};
use crate::basis::{
    cage::Published,
    cell::{
        AccessId, AccessPreparation, AccessRequest, Cell, CellId, CellObject, CellOrigin,
        CellPermit, CellRef, CellReturn, PrivateCell,
    },
    pend::{HOLDING_TURNS, HoldingAccess},
};

use crate::metal::identity::treaty::{Generation, Key};

pub(super) mod index;
pub(super) mod reference;
pub(super) mod request;
use reference::{HoldingPlan, HoldingRef};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HoldingId(Key<FlatId>, Generation);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeldAt {
    pub flat: FlatId,
    pub start: PageOffset,
    pub holding: HoldingId,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HoldingObservation {
    pub held: HeldAt,
    pub range: PageRange,
    pub cell: CellId,
    pub physical: PhysicalRange,
}

impl HeldAt {
    pub(in crate::basis::flat) fn in_scope(self, flat: FlatId) -> bool {
        self.flat == flat && self.holding.0.scope() == flat
    }
}

pub(super) struct Holding {
    pub(super) serial: Generation,
    pub(super) range: PageRange,
    pub(super) cell: Cell,
    pub(super) maintenance: Option<MaintenanceBinding>,
    pub(super) content: Option<ContentHolding>,
}

impl Holding {
    pub(super) fn ordinary(insertion: &index::HoldingInsertion<'_>, cell: Cell) -> Self {
        Self {
            serial: insertion.at().holding.1,
            range: insertion.range,
            cell,
            maintenance: None,
            content: None,
        }
    }

    pub(super) fn candidate(
        insertion: &index::HoldingInsertion<'_>,
        cell: Cell,
        request: super::MaintenanceRequestId,
    ) -> Self {
        Self {
            maintenance: Some(MaintenanceBinding::new(request)),
            content: Some(ContentHolding::candidate()),
            ..Self::ordinary(insertion, cell)
        }
    }
}

impl super::State {
    pub(in crate::basis::flat) fn publish_replacement(
        &mut self,
        turn: super::FlatTurn<'_>,
        range: PageRange,
        cell: Cell,
    ) -> HoldingObservation {
        let insertion = self
            .prepare(turn, range)
            .expect("preflighted replacement coverage");
        let (id, physical) = (cell.id(), cell.physical());
        HoldingObservation {
            held: self.publish(turn, insertion, cell),
            range,
            cell: id,
            physical,
        }
    }
}

fn holding_request(
    ticket: HoldingRequestId,
    input: HoldingOperation,
    attempt: impl FnOnce() -> Result<HoldingResult, Error>,
) -> Result<HoldingResult, Error> {
    if let Some(result) = ticket.replay(input)? {
        return Ok(result);
    }
    match attempt() {
        Ok(result) => Ok(result),
        // Another invocation can have completed the original request
        // between observation and discovery of its now-removed input.
        Err(error) => ticket.replay(input).ok().flatten().ok_or(error),
    }
}

impl Flat {
    pub(crate) fn prepare_holding(&self, expected: HeldAt) -> Result<HoldingPlan, Error> {
        if expected.flat != self.id {
            return Err(Error::Scope);
        }
        HoldingRef::new(self, expected).discover()
    }

    pub(in crate::basis::flat) fn range(
        &self,
        at: PageOffset,
        cell: CellRef,
    ) -> Result<PageRange, Error> {
        let length = self.granule.covering(cell.physical().length());
        let range = at.range(length).ok_or(Error::Scope)?;
        if range.end().get() > self.pages.get() {
            return Err(Error::Scope);
        }
        Ok(range)
    }

    pub(in crate::basis::flat) fn reference(&self, expected: HeldAt) -> Result<CellRef, Error> {
        Ok(self.prepare_holding(expected)?.reference())
    }

    pub fn inspect(&self, at: PageOffset) -> Result<Option<HoldingObservation>, Error> {
        if at.get() >= self.pages.get() {
            return Err(Error::Scope);
        }
        self.slot.state.acquire(|state| {
            state.check_instance(self.id)?;
            Ok(state.holdings.containing(at))
        })?
    }

    /// Receive the original construction's disposition under a live HOLD
    /// covering the full target interval. Replays read the original result.
    pub fn hold(
        &self,
        at: PageOffset,
        source: &'static CellOrigin,
        id: CellId,
        hold: HoldingAccess<FlatPermit>,
        ticket: HoldingRequestId,
        mode: TurnMode,
    ) -> Result<HeldAt, Error> {
        let input = HoldingOperation::Hold {
            target: self.id,
            at,
            hold: hold.reference(),
            construction: source,
            cell: id,
        };
        let result = holding_request(ticket, input, || {
            let cell = source.disposition(id)?;
            let range = self.range(at, cell)?;
            // Flat, original construction, Cell, request, and the full Holding path.
            let mut workspace = TurnWorkspace::<{ 4 + HOLDING_TURNS }>::new();
            let mut plan = workspace.plan();
            plan.insert(&self.slot.state).expect("target Flat");
            source.plan_disposition(&mut plan);
            cell.slot().plan(&mut plan);
            hold.plan(&mut plan)?;
            ticket.plan(&mut plan);
            plan.acquire(mode, |held| {
                if let Some(result) = ticket.check(held, input)? {
                    return Ok(result);
                }
                hold.resolve(held)?
                    .verify_range(self.id, range, FlatRight::Hold)?;
                let turn = super::FlatTurn::new(held);
                let position = self.locked(held)?.prepare(turn, range)?;
                let disposition = source.take_disposition(held, cell)?;
                let state = self.locked(held).expect("validated target Flat");
                let result = HoldingResult::Held(state.publish(turn, position, disposition));
                ticket.finish(held, input, result);
                Ok(result)
            })?
        })?;
        let HoldingResult::Held(held) = result else {
            unreachable!("holding request retains its original operation")
        };
        Ok(held)
    }

    /// Move a private Cell into a real Holding, without installing a byte
    /// grant or acquiring another owner. Failure retains the original input;
    /// replay uses the historical receipt and does not need the consumed Cell.
    pub fn hold_private(
        &self,
        at: PageOffset,
        source: &mut Option<PrivateCell>,
        id: CellId,
        hold: HoldingAccess<FlatPermit>,
        ticket: HoldingRequestId,
        mode: TurnMode,
    ) -> Result<HeldAt, Error> {
        let input = HoldingOperation::HoldPrivate {
            target: self.id,
            at,
            hold: hold.reference(),
            cell: id,
        };
        let result = holding_request(ticket, input, || {
            let private = source.as_ref().ok_or(Error::Gone)?;
            if private.id() != id {
                return Err(Error::Scope);
            }
            let cell = private.reference();
            let range = self.range(at, cell)?;
            // Flat, physical Cell, request and the original HOLD path.
            let mut workspace = TurnWorkspace::<{ 3 + HOLDING_TURNS }>::new();
            let mut plan = workspace.plan();
            plan.insert(&self.slot.state).expect("target Flat");
            cell.slot().plan(&mut plan);
            hold.plan(&mut plan)?;
            ticket.plan(&mut plan);
            plan.acquire(mode, |held| {
                if let Some(result) = ticket.check(held, input)? {
                    return Ok(result);
                }
                hold.resolve(held)?
                    .verify_range(self.id, range, FlatRight::Hold)?;
                let turn = super::FlatTurn::new(held);
                let position = self.locked(held)?.prepare(turn, range)?;
                cell.check_open(held)?;
                let disposition = source
                    .take()
                    .expect("preflighted private Cell")
                    .into_disposition();
                let state = self.locked(held).expect("validated target Flat");
                let result = HoldingResult::Held(state.publish(turn, position, disposition));
                ticket.finish(held, input, result);
                Ok(result)
            })?
        })?;
        let HoldingResult::Held(held) = result else {
            unreachable!("holding request retains its original operation")
        };
        Ok(held)
    }

    /// Place the unique disposition from the original shared Cell object.
    /// The original Root and prepaid exit do not move to the target Flat.
    pub fn hold_shared(
        &self,
        at: PageOffset,
        source: &Published<CellObject>,
        id: CellId,
        hold: HoldingAccess<FlatPermit>,
        ticket: HoldingRequestId,
        mode: TurnMode,
    ) -> Result<HeldAt, Error> {
        let input = HoldingOperation::HoldShared {
            target: self.id,
            at,
            hold: hold.reference(),
            publication: source.publication_id(),
            cell: id,
        };
        let result = holding_request(ticket, input, || {
            let (cell, returning) = source.discover_disposition(id, mode)?;
            let range = self.range(at, cell)?;
            let mut workspace = TurnWorkspace::<{ 6 + HOLDING_TURNS }>::new();
            let mut plan = workspace.plan();
            plan.insert(&self.slot.state).expect("target Flat");
            source.plan_disposition(&mut plan);
            cell.slot().plan(&mut plan);
            returning.plan(&mut plan);
            hold.plan(&mut plan)?;
            ticket.plan(&mut plan);
            plan.acquire(mode, |held| {
                if let Some(result) = ticket.check(held, input)? {
                    return Ok(result);
                }
                hold.resolve(held)?
                    .verify_range(self.id, range, FlatRight::Hold)?;
                let turn = super::FlatTurn::new(held);
                let position = self.locked(held)?.prepare(turn, range)?;
                let disposition = source.place(held, cell, returning)?;
                let state = self.locked(held).expect("validated target Flat");
                let result = HoldingResult::Held(state.publish(turn, position, disposition));
                ticket.finish(held, input, result);
                Ok(result)
            })?
        })?;
        let HoldingResult::Held(held) = result else {
            unreachable!("holding request retains its original operation")
        };
        Ok(held)
    }

    /// Verify full source TRANSFER and destination HOLD windows before
    /// jointly moving the original Cell and recording its new Holding.
    pub fn transfer(
        &self,
        expected: HeldAt,
        target: &Self,
        at: PageOffset,
        transfer: HoldingAccess<FlatPermit>,
        hold: HoldingAccess<FlatPermit>,
        ticket: HoldingRequestId,
        mode: TurnMode,
    ) -> Result<HeldAt, Error> {
        let input = HoldingOperation::Transfer {
            source: expected,
            transfer: transfer.reference(),
            target: target.id,
            at,
            hold: hold.reference(),
        };
        if expected.flat != self.id {
            return Err(Error::Scope);
        }
        let result = holding_request(ticket, input, || {
            if ptr::eq(self.slot, target.slot) {
                return Err(Error::Scope);
            }
            let original_plan = self.prepare_holding(expected)?;
            let cell = original_plan.reference();
            let range = target.range(at, cell)?;
            let mut workspace = TurnWorkspace::<{ 4 + 2 * HOLDING_TURNS }>::new();
            let mut plan = workspace.plan();
            original_plan.plan(&mut plan);
            plan.insert(&target.slot.state).expect("target Flat");
            transfer.plan(&mut plan)?;
            hold.plan(&mut plan)?;
            ticket.plan(&mut plan);
            plan.acquire(mode, |held| {
                if let Some(result) = ticket.check(held, input)? {
                    return Ok(result);
                }
                self.locked(held)?.check_ordinary()?;
                self.check_right(held, expected, transfer.reference(), FlatRight::Transfer)?;
                hold.resolve(held)?
                    .verify_range(target.id, range, FlatRight::Hold)?;
                original_plan.cell(held)?.check_open(held)?;
                let turn = super::FlatTurn::new(held);
                let (source, destination) = held
                    .access_pair(&self.slot.state, &target.slot.state)
                    .expect("distinct Flat slots");
                destination.check_instance(target.id)?;
                let position = destination.prepare(turn, range)?;
                let original = source.remove(expected);
                let result =
                    HoldingResult::Transferred(destination.publish(turn, position, original));
                ticket.finish(held, input, result);
                Ok(result)
            })?
        })?;
        let HoldingResult::Transferred(held) = result else {
            unreachable!("holding request retains its original operation")
        };
        Ok(held)
    }

    /// Match logical scope and exact HeldAt before preparing a byte access
    /// at the original Cell receiver. A later transfer cannot redirect it.
    pub fn select_access(
        &self,
        expected: HeldAt,
        select: HoldingAccess<FlatPermit>,
        authority: &'static CellOrigin,
        range: ByteRange,
        request: impl Into<AccessRequest>,
        receiver: &'static AccessPreparation,
        mode: TurnMode,
    ) -> Result<AccessId, Error> {
        let request = request.into();
        let original_plan = self.prepare_holding(expected)?;
        let cell = original_plan.reference();
        let pages = self.selected_pages(expected, range)?;
        // Flat, Cell, physical grant, access receiver, and the complete Holding path.
        let mut workspace = TurnWorkspace::<{ 4 + HOLDING_TURNS }>::new();
        let mut plan = workspace.plan();
        original_plan.plan(&mut plan);
        select.plan(&mut plan)?;
        authority.plan_access_preparation(&mut plan, cell, receiver);
        plan.acquire(mode, |held| {
            original_plan.cell(held)?;
            self.check_selection(held, expected, pages, select)?;
            Ok(authority.prepare_locked(held, cell, range, request, receiver)?)
        })?
    }

    /// Select a physical range of the exact logical Holding using the
    /// independently installed Cell permit. Neither grant substitutes for
    /// the other, and a later Transfer cannot redirect the preparation.
    pub fn select_shared(
        &self,
        expected: HeldAt,
        select: HoldingAccess<FlatPermit>,
        physical: HoldingAccess<CellPermit>,
        range: ByteRange,
        request: AccessRequest,
        receiver: &'static AccessPreparation,
        mode: TurnMode,
    ) -> Result<AccessId, Error> {
        let original = self.prepare_holding(expected)?;
        let cell = original.reference();
        let pages = self.selected_pages(expected, range)?;
        let mut workspace = TurnWorkspace::<{ 3 + 2 * HOLDING_TURNS }>::new();
        let mut plan = workspace.plan();
        original.plan(&mut plan);
        receiver.plan_shared(&mut plan, cell, physical)?;
        select.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            original.cell(held)?;
            self.check_selection(held, expected, pages, select)?;
            Ok(receiver.prepare_shared(held, cell, range, request, physical)?)
        })?
    }

    fn selected_pages(&self, expected: HeldAt, range: ByteRange) -> Result<PageRange, Error> {
        let logical_page = |offset: u64| {
            expected
                .start
                .get()
                .checked_add(offset)
                .map(PageOffset::new)
                .ok_or(Error::Scope)
        };
        let first = logical_page(range.start().get() / self.granule.get())?;
        let end = logical_page(1 + (range.end().get() - 1) / self.granule.get())?;
        PageRange::new(first, end).ok_or(Error::Scope)
    }

    fn check_selection(
        &self,
        held: &mut TurnAccess<'_>,
        expected: HeldAt,
        pages: PageRange,
        select: HoldingAccess<FlatPermit>,
    ) -> Result<(), Error> {
        let state = self.locked(held)?;
        state.check_ordinary()?;
        if !state.original(expected)?.range.covers(pages) {
            return Err(Error::Scope);
        }
        select
            .resolve(held)?
            .verify(expected, pages, FlatRight::Select)
    }

    /// Permanently shut the physical admission and move the exact Cell to
    /// its prepaid independent return position in the same joint commit.
    /// The logical interval can be reused immediately; physical RAM cannot.
    pub fn release(
        &self,
        expected: HeldAt,
        receiver: &'static CellReturn,
        release: HoldingAccess<FlatPermit>,
        ticket: HoldingRequestId,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let input = HoldingOperation::Release {
            source: expected,
            release: release.reference(),
            receiver,
        };
        if expected.flat != self.id {
            return Err(Error::Scope);
        }
        holding_request(ticket, input, || {
            self.with_holding_plan::<{ 4 + HOLDING_TURNS }, _>(
                expected,
                mode,
                |plan| {
                    receiver.plan(plan);
                    release.plan(plan)?;
                    ticket.plan(plan);
                    Ok(())
                },
                |held, cell| {
                    if let Some(result) = ticket.check(held, input)? {
                        return Ok(result);
                    }
                    self.locked(held)?.check_ordinary()?;
                    self.check_right(held, expected, release.reference(), FlatRight::Release)?;
                    let prepaid = self.locked(held)?.original(expected)?.cell.prepaid_return();
                    receiver.check_disposition(held, cell.id(), prepaid)?;
                    cell.check_open(held)?;
                    let state = self.locked(held).expect("validated source Flat");
                    let original = state.remove(expected);
                    original
                        .shut_disposition(held)
                        .expect("preflighted open Cell");
                    receiver.receive_disposition(held, original);
                    let result = HoldingResult::Released {
                        held: expected,
                        cell: cell.id(),
                    };
                    ticket.finish(held, input, result);
                    Ok(result)
                },
            )
        })?;
        Ok(())
    }

    // Keep the original Holding identity and the actual Cell protected
    // together for each bounded joint decision.
    pub(in crate::basis::flat) fn with_holding<R>(
        &self,
        expected: HeldAt,
        mode: TurnMode,
        apply: impl FnOnce(&mut TurnAccess<'_>, CellRef) -> Result<R, Error>,
    ) -> Result<R, Error> {
        self.with_holding_plan::<2, R>(expected, mode, |_| Ok(()), apply)
    }

    pub(in crate::basis::flat) fn with_holding_plan<'a, const N: usize, R>(
        &'a self,
        expected: HeldAt,
        mode: TurnMode,
        extend: impl FnOnce(&mut TurnPlan<'a, '_>) -> Result<(), Error>,
        apply: impl FnOnce(&mut TurnAccess<'_>, CellRef) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let original = self.prepare_holding(expected)?;
        let mut workspace = TurnWorkspace::<N>::new();
        let mut plan = workspace.plan();
        original.plan(&mut plan);
        extend(&mut plan)?;
        plan.acquire(mode, |held| {
            let cell = original.cell(held)?;
            apply(held, cell)
        })?
    }
}
