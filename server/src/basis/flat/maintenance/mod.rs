//! Flat maintenance admission and its concrete protected transitions.

use crate::basis::care::CareReceiver;

use crate::{
    basis::{
        material::{CareExit, CareId, CareMode, CellLocator, Disposition, grip},
        pend::{HOLDING_TURNS, HoldingIdentity},
    },
    utils::sync::treaty::{TurnAccess, TurnMode},
};

use super::{Error, Flat, FlatPermit, FlatRight, HeldAt, TurnScope, data::Boundary};

mod control;
pub use control::CareControl;
use control::Successor;
pub(crate) use control::maintenance_successor;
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

/// Withdraw an unbegun consent by its original controller. Offer identity
/// survives revocation of the grant or retirement of the original Slot.
pub fn cancel_maintenance_offer(
    ticket: CareRequestId,
    current: impl Into<CareControl>,
) -> Result<(), Error> {
    ticket.cancel_offer(current.into().identity())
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

    fn begin_consented(
        &self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        cell: CellLocator,
        ticket: CareRequestId,
        current: HoldingIdentity,
        successor: Successor,
    ) -> Result<CareId, Error> {
        let offer = ticket.consented_offer(held, at, current, successor)?;
        self.check_unmaintained(held, at)?;
        let round = cell.begin_maintenance(held, offer.mode, current)?;
        self.bind_request(held, at, ticket);
        ticket.start(held, offer, round);
        Ok(round)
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

    fn succeed_held(
        &self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        cell: CellLocator,
        round: Option<CareId>,
        ticket: CareRequestId,
        proposed: CareControl,
    ) -> Result<(), Error> {
        let Some(round) = round else {
            return ticket.accept(held, at, proposed.successor());
        };
        self.bound_care(held, at, cell, ticket)?
            .takeover(held, cell, round, proposed)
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

    /// Finish the preflighted physical round. The original Flat still
    /// owns its Care binding until any Data decision has been committed.
    pub(super) fn commit_cell_exit<'held>(
        held: &mut TurnAccess<'held>,
        cell: CellLocator,
        prepared: &PreparedExit<'held>,
    ) -> Result<(), Error> {
        let CareReceipt {
            round,
            after,
            result,
            ..
        } = prepared.receipt;
        let exit = match result {
            CareResult::Opened => CareExit::Open,
            CareResult::Released | CareResult::Converted => CareExit::Shut,
        };
        cell.finish_maintenance_exit(held, round, after, exit)
            .map_err(Error::from)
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

impl Flat {
    /// Recover the original in-flight receiver through the Slot and check
    /// its registration with the Cell. An independent worker can settle it
    /// after either controller or the initiating caller disappears.
    pub fn maintenance_receiver(
        &self,
        expected: HeldAt,
        id: CareId,
        access: grip::Id,
        mode: TurnMode,
    ) -> Result<CareReceiver, Error> {
        self.with_slot(expected, mode, |held, cell| {
            let receiver = self
                .locked(held)?
                .original(expected)?
                .care()
                .and_then(|binding| binding.receiver)
                .ok_or(Error::Scope)?;
            cell.check_maintenance_receiver(held, id, access, receiver.id())?;
            Ok(receiver)
        })
    }
}
