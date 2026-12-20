//! Flat maintenance admission and its concrete protected transitions.

use crate::{
    basis::{
        care::{CareId, CareMode, CarePhase, CareReceiver},
        material::{CareExit, CellLocator, Disposition, grip},
        pend::HOLDING_TURNS,
    },
    utils::sync::treaty::{TurnAccess, TurnMode},
};

use super::{Error, Flat, FlatPermit, FlatRight, HeldAt, TurnScope, data::Boundary};

mod control;
pub use control::CareControl;
use control::Successor;
use metal::memory::access::treaty::ram::synchronize_coherent;
mod ordinary;
mod request;
mod resident;
pub use request::{CareReceipt, CareRequest, CareRequestId, CareRequestState, CareResult};

#[derive(Clone, Copy)]
pub(super) struct CareBinding {
    request: CareRequestId,
    receiver: Option<CareReceiver>,
}

impl CareBinding {
    pub(super) fn new(request: CareRequestId) -> Self {
        Self {
            request,
            receiver: None,
        }
    }

    pub(super) fn request(self) -> CareRequestId {
        self.request
    }

    pub(super) fn receiver(self) -> Option<CareReceiver> {
        self.receiver
    }

    fn attach(&mut self, receiver: CareReceiver) {
        assert!(self.receiver.is_none(), "original empty receiver edge");
        self.receiver = Some(receiver);
    }

    fn detach(&mut self, receiver: CareReceiver) {
        assert!(self.receiver == Some(receiver), "original receiver edge");
        self.receiver = None;
    }
}

/// The checked logical exit of an exact physical boundary. It is consumed
/// under the same uninterrupted Turn, also for multi-input conversion.
pub(super) struct PreparedExit<'held> {
    ticket: CareRequestId,
    receipt: CareReceipt,
    _turn: TurnScope<'held>,
}

impl<'held> PreparedExit<'held> {
    /// Finish the preflighted physical round. The original Flat still
    /// owns its Care binding until any Data decision has been committed.
    pub(super) fn commit_cell(
        &self,
        held: &mut TurnAccess<'held>,
        cell: CellLocator,
    ) -> Result<(), Error> {
        let CareReceipt {
            round,
            after,
            result,
            ..
        } = self.receipt;
        let exit = match result {
            CareResult::Opened => CareExit::Open,
            CareResult::Released | CareResult::Converted => CareExit::Shut,
        };
        cell.finish_maintenance_exit(held, round, after, exit)
            .map_err(Error::from)
    }

    pub(super) fn removal(
        &self,
        content: Option<&super::data::SettledContent<'held>>,
    ) -> (HeldAt, CareRequestId) {
        assert_ne!(self.receipt.result, CareResult::Opened);
        if let Some(settled) = content {
            assert_eq!(self.receipt.result, CareResult::Released);
            let boundary = settled.boundary();
            assert_eq!(boundary.held, self.receipt.held);
            assert_eq!(boundary.maintenance, self.receipt.round);
            assert_eq!(boundary.after, self.receipt.after);
        }
        (self.receipt.held, self.ticket)
    }
}

/// Flat, Cell, request, and two independently installed grants.
pub(crate) const PAIR_MAINTENANCE_TURNS: usize = 3 + 2 * HOLDING_TURNS;

impl Flat {
    pub(super) fn check_unmaintained(
        &self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
    ) -> Result<(), Error> {
        if self.locked(held)?.original(at)?.care().is_some() {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    pub(super) fn bind_request(
        &self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        request: CareRequestId,
    ) {
        let original = self
            .locked(held)
            .expect("original Flat locked")
            .original_mut(at)
            .expect("preflighted Slot");
        original.bind_care(request);
    }

    fn bound_care(
        &self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        cell: CellLocator,
        ticket: CareRequestId,
    ) -> Result<CareBinding, Error> {
        let original = self.locked(held)?.original(at)?;
        let binding = original.care().ok_or(Error::Scope)?;
        if original.cell.id() != cell.id() || binding.request != ticket {
            return Err(Error::Scope);
        }
        Ok(binding)
    }

    // Observe the active request by reference. Only the exact preflighted
    // receipt must survive the following Cell checks in this Turn.
    fn prepare_exit<'held>(
        &self,
        held: &mut TurnAccess<'held>,
        cell: CellLocator,
        boundary: Boundary,
        ticket: CareRequestId,
        result: CareResult,
        check_controller: impl FnOnce(&mut TurnAccess<'held>) -> Result<(), Error>,
    ) -> Result<PreparedExit<'held>, Error> {
        let binding = self.bound_care(held, boundary.held, cell, ticket)?;
        let receipt = ticket.active(held, boundary.maintenance)?.receipt(
            boundary.held,
            boundary.after,
            result,
        );
        check_controller(held)?;
        if binding.receiver.is_some() {
            return Err(Error::Conflict);
        }
        cell.check_maintenance_exit(held, receipt.round, receipt.after)?;
        Ok(PreparedExit {
            ticket,
            receipt,
            _turn: TurnScope::new(held),
        })
    }

    pub(super) fn check_controlled_exit<'held>(
        &self,
        held: &mut TurnAccess<'held>,
        cell: CellLocator,
        boundary: Boundary,
        ticket: CareRequestId,
        control: CareControl,
        result: CareResult,
    ) -> Result<PreparedExit<'held>, Error> {
        self.check_maintenance_control(held, boundary.held, control)?;
        self.prepare_exit(held, cell, boundary, ticket, result, |held| {
            cell.check_maintenance_control(held, boundary.maintenance, control.identity())
                .map_err(|error| match error {
                    crate::basis::material::Error::Scope => Error::Scope,
                    other => other.into(),
                })
        })
    }

    /// Only Open keeps this Slot. Restore and Resume have already published
    /// their new content before the binding is removed.
    pub(super) fn finish_open<'held>(
        &self,
        held: &mut TurnAccess<'held>,
        exit: PreparedExit<'held>,
    ) {
        assert_eq!(exit.receipt.result, CareResult::Opened);
        let binding = self
            .locked(held)
            .expect("original Flat locked")
            .reopen(exit.receipt.held);
        assert_eq!(binding.request, exit.ticket);
        assert!(binding.receiver.is_none());
        exit.ticket.finish(held, exit.receipt);
    }

    /// Release and conversion consume the exact active Slot, never reopening
    /// it. The caller preflights the destination and owns the returned Cell.
    pub(super) fn consume_maintained<'held>(
        &self,
        held: &mut TurnAccess<'held>,
        exit: PreparedExit<'held>,
        content: Option<super::data::SettledContent<'held>>,
    ) -> Disposition {
        let cell = self
            .locked(held)
            .expect("original Flat locked")
            .remove_maintained(&exit, content);
        exit.ticket.finish(held, exit.receipt);
        cell
    }

    pub(super) fn check_settlement<'held>(
        &self,
        held: &mut TurnAccess<'held>,
        cell: CellLocator,
        boundary: Boundary,
        ticket: CareRequestId,
        delete: super::FlatDelete,
    ) -> Result<PreparedExit<'held>, Error> {
        delete.check_withdrawal(held, self, boundary.held)?;
        self.prepare_exit(held, cell, boundary, ticket, CareResult::Released, |_| {
            Ok(())
        })
    }
}

impl HeldAt {
    pub(in crate::basis) fn check_receiver(
        self,
        held: &mut TurnAccess<'_>,
        cell: CellLocator,
        expected: Option<CareReceiver>,
    ) -> Result<(), Error> {
        self.candidate(cell).cell(held)?;
        let binding = self.locked(held)?.care().ok_or(Error::Scope)?;
        if binding.receiver != expected {
            return Err(if expected.is_none() {
                Error::Conflict
            } else {
                Error::Scope
            });
        }
        Ok(())
    }

    pub(in crate::basis) fn attach_receiver(
        self,
        held: &mut TurnAccess<'_>,
        receiver: CareReceiver,
    ) {
        self.locked(held)
            .expect("preflighted Slot")
            .care_mut()
            .expect("preflighted maintenance")
            .attach(receiver);
    }

    pub(in crate::basis) fn detach_receiver(
        self,
        held: &mut TurnAccess<'_>,
        receiver: CareReceiver,
    ) {
        self.locked(held)
            .expect("preflighted Slot")
            .care_mut()
            .expect("preflighted maintenance")
            .detach(receiver);
    }
}

impl CareId {
    pub fn phase(self, flat: &Flat, expected: HeldAt, mode: TurnMode) -> Result<CarePhase, Error> {
        flat.with_slot(expected, mode, |held, cell| {
            Ok(cell.maintenance_phase(held, self)?)
        })
    }

    /// Capture the Cell's exact round through the original Slot.
    pub fn observe_quiescence(
        self,
        flat: &Flat,
        expected: HeldAt,
        after: Option<grip::Id>,
        mode: TurnMode,
    ) -> Result<crate::basis::care::CareObservation, Error> {
        flat.with_slot(expected, mode, |held, cell| {
            Ok(cell.quiescence_observation(held, self, after)?)
        })
    }

    /// Reacquire the single original Draining cursor, including after
    /// the discovery worker was interrupted. No new access is issued.
    pub fn accesses(
        self,
        flat: &Flat,
        expected: HeldAt,
        mode: TurnMode,
    ) -> Result<grip::Scan, Error> {
        flat.with_slot(expected, mode, |held, cell| {
            cell.maintenance_phase(held, self)?;
            Ok(grip::Scan::maintaining(self, cell.slot(), held)?)
        })
    }

    /// Advance one original drain or visibility step. The actual empty
    /// AccessStore admits Synchronizing; a separate qualified coherent
    /// memory barrier outside Turns admits Quiescent for that same round.
    ///
    /// # Safety
    /// Only coherent Normal CPU RAM is admitted by this local profile.
    /// The original owner excludes all independent accesses (including
    /// remote processors, devices and noncoherent aliases) and keeps
    /// the backing mapping valid. All previously accepted accesses must
    /// complete their own actual retirement contracts. A fence is not
    /// a substitute for those contracts or any required cache maintenance.
    pub unsafe fn advance(
        self,
        flat: &Flat,
        expected: HeldAt,
        mode: TurnMode,
    ) -> Result<CarePhase, Error> {
        use core::ops::ControlFlow::{Break, Continue};

        // A drain which just became empty still returns Synchronizing.
        // Only a subsequent call may perform the barrier outside the Turn.
        let step = flat.with_slot(expected, mode, |held, cell| {
            Ok(match cell.maintenance_phase(held, self)? {
                CarePhase::Draining { .. } => Break(cell.advance_drain(held, self)?),
                CarePhase::Synchronizing { after } => Continue(after),
                other => Break(other),
            })
        })?;
        let after = match step {
            Break(phase) => return Ok(phase),
            Continue(after) => after,
        };
        synchronize_coherent();
        flat.with_slot(expected, mode, |held, cell| {
            Ok(unsafe { cell.finish_synchronization(held, self, after) }?)
        })
    }

    /// Recover the original in-flight receiver through the Slot and check
    /// its registration with the Cell. An independent worker can settle it
    /// after either controller or the initiating caller disappears.
    pub fn receiver(
        self,
        flat: &Flat,
        expected: HeldAt,
        access: grip::Id,
        mode: TurnMode,
    ) -> Result<CareReceiver, Error> {
        flat.with_slot(expected, mode, |held, cell| {
            let receiver = flat
                .locked(held)?
                .original(expected)?
                .care()
                .and_then(|binding| binding.receiver)
                .ok_or(Error::Scope)?;
            cell.check_maintenance_receiver(held, self, access, receiver.id())?;
            Ok(receiver)
        })
    }
}
