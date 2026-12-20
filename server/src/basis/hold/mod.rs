//! Hold a unique disposition at an exact logical position. Flat checks
//! the grants and the physical Cell before committing the Slot and receipt.
//! The local transitions live together in slot.rs. Page arithmetic and the
//! immutable position are independent of either owner in flat.rs.

use super::{
    cage::Published,
    cell::CellId,
    material::{self, CellLocator, CellObject, CellPermit, CellReturn, PrivateCell, grip},
    pend::{self, HOLDING_PINS, HOLDING_TURNS, HoldingAccess},
};
use crate::utils::{
    identity::treaty::Generation,
    sync::treaty::{
        TurnAccess, TurnAcquireError, TurnLock, TurnMode, TurnPlan, TurnScope, TurnWorkspace,
    },
};
use core::ptr;
use limen_treaty::model::{PageOffset, PageRange};
use metal::model::{ByteRange, PageCount, PageSize};

mod authority;
mod construction;
mod conversion;
pub mod data;
pub mod flat;
mod identity;
pub(in crate::basis) mod maintenance;
mod request;
mod result;
mod retirement;
mod slot;
pub(in crate::basis) mod snapshot;
mod storage;

use super::care::{CareControl, CareReceiver, CareRequest, CareRequestId, CareResult};
pub(super) use authority::{DeriveSeal, IssueSeal};
pub use authority::{FlatIssuer, FlatPermit, FlatRight};
pub use construction::{FlatObject, FlatObjectSlot};
#[cfg(test)]
pub(crate) use conversion::tests::{interleave_merge, interleave_split};
pub use conversion::{ConversionReceipt, ConversionSource, FlatConversion};
pub use data::{
    ContentConfirmation, ContentConfirmationReceipt, ContentError, ContentEvidenceConsent,
    ContentEvidenceIssue, ContentEvidenceIssuer, ContentEvidenceOffer, ContentEvidenceReceiver,
    ContentEvidenceRole, ContentHistoryCursor, ContentHistoryDiscovery, ContentStorage, Decision,
    Publication, RECOVERY_ROLE_COUNT, RecoverableConstruction, RecoverableObject, RecoveryConsent,
    RecoveryHolding, RecoveryIssue, RecoveryIssuer, RecoveryOffer, RecoveryPermit,
    RecoveryReceiver, RecoveryReference, RecoveryRole,
};
pub(super) use data::{EvidenceIssueSeal, FoundingSeal};
pub use data::{RecoveryWindow, ResidentPage};
pub use identity::FlatId;
pub(crate) use maintenance::{PAIR_MAINTENANCE_TURNS, maintenance_successor};
pub use request::{SlotOperation, SlotReceipt, SlotRequest, SlotRequestId, SlotResult};
pub use retirement::{
    DeleteReceipt, FlatDelete, FlatRetirement, FlatReturn, RecoveryDeleteReceiver,
    RetirementMaintenance, RetirementProgress,
};
pub use slot::{HeldAt, SlotObservation, SlotStorage};
use slot::{SlotInsertion, SlotPlan, SlotRecord, State};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquire(TurnAcquireError),
    Cell(material::Error),
    Cage(super::cage::Error),
    Content(ContentError),
    Pend(pend::Error),
    Source(crate::utils::allocator::treaty::Error),
    Capacity,
    Exhausted,
    Conflict,
    Scope,
    Gone,
    Shut,
}

impl From<super::cage::Error> for Error {
    fn from(error: super::cage::Error) -> Self {
        Self::Cage(error)
    }
}

impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}

impl From<material::Error> for Error {
    fn from(error: material::Error) -> Self {
        Self::Cell(error)
    }
}

impl From<ContentError> for Error {
    fn from(error: ContentError) -> Self {
        Self::Content(error)
    }
}

impl From<pend::Error> for Error {
    fn from(error: pend::Error) -> Self {
        Self::Pend(error)
    }
}

impl From<crate::utils::allocator::treaty::Error> for Error {
    fn from(error: crate::utils::allocator::treaty::Error) -> Self {
        Self::Source(error)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    /// The slot has never issued a Flat identity.
    Vacant,
    Living,
    Retiring,
    Retired,
}

/// Prepaid resident instance and sparse SlotRecord storage. Only a fully
/// retired generation releases the slot for another publication.
pub type FlatStorage = storage::Position<State>;

/// A trusted kernel binding to one exact Flat generation. It
/// contains no borrow of mutable instance or SlotRecord storage.
pub struct Flat {
    id: FlatId,
    layout: flat::Layout,
}

impl Flat {
    fn bind(id: FlatId, pages: PageCount, granule: PageSize) -> Self {
        Self {
            id,
            layout: flat::Layout::new(pages, granule),
        }
    }

    fn locked<'a>(&self, held: &'a mut TurnAccess<'_>) -> Result<&'a mut State, Error> {
        let state = held
            .access(&self.id.storage().state)
            .expect("original Flat slot");
        state.check_instance(self.id)?;
        Ok(state)
    }

    /// Rebind the same immutable coordinates inside Flat. No disposition,
    /// grant or DELETE authority is copied with this locator.
    fn rebind(&self) -> Self {
        Self { ..*self }
    }

    pub fn id(&self) -> FlatId {
        self.id
    }

    pub fn phase(&self) -> Result<Phase, Error> {
        self.id.storage().state.acquire(|state| {
            state.check_instance(self.id)?;
            Ok(state.phase())
        })?
    }

    pub(crate) fn prepare_slot(&self, expected: HeldAt) -> Result<SlotPlan, Error> {
        if expected.flat() != self.id {
            return Err(Error::Scope);
        }
        expected.discover()
    }

    fn range(&self, at: PageOffset, cell: CellLocator) -> Result<PageRange, Error> {
        self.layout
            .place(at, cell.physical().length())
            .ok_or(Error::Scope)
    }

    fn reference(&self, expected: HeldAt) -> Result<CellLocator, Error> {
        Ok(self.prepare_slot(expected)?.reference())
    }

    pub fn inspect(&self, at: PageOffset) -> Result<Option<SlotObservation>, Error> {
        if !self.layout.contains(at) {
            return Err(Error::Scope);
        }
        self.id.storage().state.acquire(|state| {
            state.check_instance(self.id)?;
            Ok(state.containing(at))
        })?
    }

    /// Move a private Cell into a real SlotRecord, without installing a byte
    /// grant or acquiring another owner. Failure retains the original input;
    /// replay uses the historical receipt and does not need the consumed Cell.
    pub fn hold_private(
        &self,
        at: PageOffset,
        source: &mut Option<PrivateCell>,
        id: CellId,
        hold: HoldingAccess<FlatPermit>,
        ticket: SlotRequestId,
        mode: TurnMode,
    ) -> Result<HeldAt, Error> {
        let input = SlotOperation::hold_private(self.id, at, hold.reference(), id);
        let result = ticket.attempt(input, || {
            let private = source.as_ref().ok_or(Error::Gone)?;
            if private.id() != id {
                return Err(Error::Scope);
            }
            let cell = private.reference();
            let range = self.range(at, cell)?;
            // Flat, physical Cell, request and the original HOLD path.
            let mut workspace = TurnWorkspace::<{ 3 + HOLDING_TURNS }>::new();
            let mut pins = [const { None }; HOLDING_PINS];
            let mut plan = workspace.plan_with_pins(&mut pins);
            self.id.storage().plan(&mut plan);
            cell.slot().plan(&mut plan);
            hold.plan(&mut plan)?;
            ticket.plan(&mut plan);
            plan.acquire(mode, |held| {
                if let Some(result) = ticket.check(held, input)? {
                    return Ok(result);
                }
                hold.resolve(held)?
                    .verify_range(self.id, range, FlatRight::Hold)?;
                let turn = TurnScope::new(held);
                let position = self.locked(held)?.prepare(turn, range)?;
                cell.check_open(held)?;
                let disposition = source
                    .take()
                    .expect("preflighted private Cell")
                    .into_disposition();
                let state = self.locked(held).expect("validated target Flat");
                let result = SlotResult::Held(state.publish(turn, position, disposition, None));
                ticket.finish(held, input, result);
                Ok(result)
            })?
        })?;
        let SlotResult::Held(held) = result else {
            unreachable!("slot request retains its original operation")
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
        ticket: SlotRequestId,
        mode: TurnMode,
    ) -> Result<HeldAt, Error> {
        let input =
            SlotOperation::hold_shared(self.id, at, hold.reference(), source.publication_id(), id);
        let result = ticket.attempt(input, || {
            let (cell, returning) = source.discover_disposition(id, mode)?;
            let range = self.range(at, cell)?;
            let mut workspace = TurnWorkspace::<{ 6 + HOLDING_TURNS }>::new();
            let mut pins = [const { None }; HOLDING_PINS];
            let mut plan = workspace.plan_with_pins(&mut pins);
            self.id.storage().plan(&mut plan);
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
                let turn = TurnScope::new(held);
                let position = self.locked(held)?.prepare(turn, range)?;
                let disposition = source.place(held, cell, returning)?;
                let state = self.locked(held).expect("validated target Flat");
                let result = SlotResult::Held(state.publish(turn, position, disposition, None));
                ticket.finish(held, input, result);
                Ok(result)
            })?
        })?;
        let SlotResult::Held(held) = result else {
            unreachable!("slot request retains its original operation")
        };
        Ok(held)
    }

    /// Verify full source TRANSFER and destination HOLD windows before
    /// jointly moving the original Cell and recording its new SlotRecord.
    pub fn transfer(
        &self,
        expected: HeldAt,
        target: &Self,
        at: PageOffset,
        transfer: HoldingAccess<FlatPermit>,
        hold: HoldingAccess<FlatPermit>,
        ticket: SlotRequestId,
        mode: TurnMode,
    ) -> Result<HeldAt, Error> {
        let input = SlotOperation::transfer(
            expected,
            transfer.reference(),
            target.id,
            at,
            hold.reference(),
        );
        if expected.flat() != self.id {
            return Err(Error::Scope);
        }
        let result = ticket.attempt(input, || {
            if ptr::eq(self.id.storage(), target.id.storage()) {
                return Err(Error::Scope);
            }
            let original_plan = self.prepare_slot(expected)?;
            let cell = original_plan.reference();
            let range = target.range(at, cell)?;
            let mut workspace = TurnWorkspace::<{ 4 + 2 * HOLDING_TURNS }>::new();
            let mut pins = [const { None }; 2 * HOLDING_PINS];
            let mut plan = workspace.plan_with_pins(&mut pins);
            original_plan.plan(&mut plan);
            target.id.storage().plan(&mut plan);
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
                let turn = TurnScope::new(held);
                let (source, destination) = held
                    .access_pair(&self.id.storage().state, &target.id.storage().state)
                    .expect("distinct Flat slots");
                destination.check_instance(target.id)?;
                let position = destination.prepare(turn, range)?;
                let original = source.remove(expected);
                let result =
                    SlotResult::Transferred(destination.publish(turn, position, original, None));
                ticket.finish(held, input, result);
                Ok(result)
            })?
        })?;
        let SlotResult::Transferred(held) = result else {
            unreachable!("slot request retains its original operation")
        };
        Ok(held)
    }

    /// Select a physical range of the exact logical SlotRecord using the
    /// independently installed Cell permit. Neither grant substitutes for
    /// the other, and a later Transfer cannot redirect the preparation.
    pub fn select_shared(
        &self,
        expected: HeldAt,
        select: HoldingAccess<FlatPermit>,
        physical: HoldingAccess<CellPermit>,
        range: ByteRange,
        request: grip::Spec,
        receiver: &'static grip::Palm,
        mode: TurnMode,
    ) -> Result<grip::Id, Error> {
        let original = self.prepare_slot(expected)?;
        let cell = original.reference();
        let pages = self
            .layout
            .select(expected.start, range)
            .ok_or(Error::Scope)?;
        let mut workspace = TurnWorkspace::<{ 3 + 2 * HOLDING_TURNS }>::new();
        let mut pins = [const { None }; 2 * HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        original.plan(&mut plan);
        receiver.plan_shared(&mut plan, cell, physical)?;
        select.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            original.cell(held)?;
            let state = self.locked(held)?;
            state.check_ordinary()?;
            if !state.original(expected)?.range.covers(pages) {
                return Err(Error::Scope);
            }
            select
                .resolve(held)?
                .verify(expected, pages, FlatRight::Select)?;
            Ok(receiver.prepare_shared(held, cell, range, request, physical)?)
        })?
    }

    /// Permanently shut the physical admission and move the exact Cell to
    /// its prepaid independent return position in the same joint commit.
    /// The logical interval can be reused immediately; physical RAM cannot.
    pub fn release(
        &self,
        expected: HeldAt,
        receiver: &'static CellReturn,
        release: HoldingAccess<FlatPermit>,
        ticket: SlotRequestId,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let input = SlotOperation::release(expected, release.reference(), receiver);
        if expected.flat() != self.id {
            return Err(Error::Scope);
        }
        ticket.attempt(input, || {
            self.with_slot_plan::<{ 4 + HOLDING_TURNS }, HOLDING_PINS, _>(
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
                    let result = SlotResult::Released {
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

    // Keep the original SlotRecord identity and the actual Cell protected
    // together for each bounded joint decision.
    pub(in crate::basis) fn with_slot<R>(
        &self,
        expected: HeldAt,
        mode: TurnMode,
        apply: impl FnOnce(&mut TurnAccess<'_>, CellLocator) -> Result<R, Error>,
    ) -> Result<R, Error> {
        self.with_slot_plan::<2, 0, R>(expected, mode, |_| Ok(()), apply)
    }

    pub(in crate::basis) fn with_slot_plan<'a, const N: usize, const PINS: usize, R>(
        &'a self,
        expected: HeldAt,
        mode: TurnMode,
        extend: impl FnOnce(&mut TurnPlan<'a, '_>) -> Result<(), Error>,
        apply: impl FnOnce(&mut TurnAccess<'_>, CellLocator) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let original = self.prepare_slot(expected)?;
        let mut workspace = TurnWorkspace::<N>::new();
        let mut pins = [const { None }; PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        original.plan(&mut plan);
        extend(&mut plan)?;
        plan.acquire(mode, |held| {
            let cell = original.cell(held)?;
            apply(held, cell)
        })?
    }
}
