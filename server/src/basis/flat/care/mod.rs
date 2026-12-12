//! Flat maintenance admission and its concrete protected transitions.

use metal::model::ByteRange;

use crate::{
    basis::{
        cell::{
            CareExit, CareId, CareMode, CellLocator, CellPermit, ControlRef, UseId,
            care::usage::AccessSpec,
        },
        pend::{HOLDING_TURNS, HoldingAccess},
    },
    utils::sync::treaty::TurnAccess,
};

use super::{Error, Flat, FlatPermit, FlatRight, FlatTurn, HeldAt};

pub(super) mod control;
pub use control::CareControl;
use control::ControlObservation;
pub(crate) use control::maintenance_successor;
mod copy;
mod ordinary;
mod receiver;
pub(super) mod request;
mod resident;
mod zero;
pub use copy::CareCopy;
#[cfg(test)]
pub(crate) use copy::while_copy_executing;
pub use receiver::{CareOutcome, CareReceiver};
use request::{Active, Duty, Pact};
pub use request::{CareReceipt, CareRequest, CareRequestId, CareRequestState, CareResult};
pub use zero::CareZero;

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

pub(super) enum Settlement {
    Delete(super::FlatDelete),
    CandidateWithdrawal(super::FlatDelete),
}

/// The original Holding's binding and its active request in one joint Turn.
struct BoundRequest<'held> {
    active: Active,
    binding: CareBinding,
    cell: CellLocator,
    turn: FlatTurn<'held>,
}

impl<'held> BoundRequest<'held> {
    fn prepare_exit(
        self,
        held: &mut TurnAccess<'held>,
        after: Option<UseId>,
        result: CareResult,
    ) -> Result<PreparedExit<'held>, Error> {
        if self.binding.receiver.is_some() {
            return Err(Error::Conflict);
        }
        let receipt = self.active.receipt(after, result);
        self.cell
            .check_maintenance_exit(held, receipt.round, after)?;
        Ok(PreparedExit {
            ticket: self.binding.request,
            control: self.active.duty.current(),
            receipt,
            _turn: self.turn,
        })
    }
}

/// The checked logical exit of an exact physical boundary. It is consumed
/// under the same uninterrupted Turn, also for multi-input conversion.
pub(super) struct PreparedExit<'held> {
    ticket: CareRequestId,
    control: ControlObservation,
    receipt: CareReceipt,
    _turn: FlatTurn<'held>,
}

#[derive(Clone, Copy)]
struct ObservedSlice {
    held: HeldAt,
    round: CareId,
    after: Option<UseId>,
    control: ControlRef,
    authority: HoldingAccess<CellPermit>,
    range: ByteRange,
}

impl ObservedSlice {
    fn physical(self) -> AccessSpec {
        AccessSpec {
            round: self.round,
            after: self.after,
            control: self.control,
            authority: self.authority,
            range: self.range,
        }
    }
}

/// An exact held boundary and independently authorized byte range.
#[derive(Clone, Copy)]
pub struct CareSlice<C = HoldingAccess<FlatPermit>> {
    pub held: HeldAt,
    pub round: CareId,
    pub after: Option<UseId>,
    pub control: C,
    pub authority: HoldingAccess<CellPermit>,
    pub range: ByteRange,
}

impl<C: Into<CareControl>> CareSlice<C> {
    fn observe_control(self) -> (ObservedSlice, CareControl) {
        let control = self.control.into();
        let observed = ObservedSlice {
            held: self.held,
            round: self.round,
            after: self.after,
            control: control.reference().physical(),
            authority: self.authority,
            range: self.range,
        };
        (observed, control)
    }
}

/// Withdraw an unbegun consent by its original controller. Offer identity
/// survives revocation of the grant or retirement of the original Holding.
pub fn cancel_maintenance_offer(
    ticket: CareRequestId,
    current: impl Into<CareControl>,
) -> Result<(), Error> {
    ticket.cancel_offer(current.into().reference())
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
            .expect("preflighted Holding");
        original.bind_care(request);
    }

    pub(super) fn begin_consented(
        &self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        cell: CellLocator,
        ticket: CareRequestId,
        current: ControlObservation,
        successor: ControlObservation,
    ) -> Result<CareId, Error> {
        let offer = ticket.consented_offer(held, at, cell.id(), current, successor)?;
        self.check_unmaintained(held, at)?;
        let round = cell.begin_maintenance(held, offer.mode, current.physical())?;
        self.bind_request(held, at, ticket);
        ticket.start(held, offer, round);
        Ok(round)
    }

    fn active_request<'held>(
        &self,
        held: &mut TurnAccess<'held>,
        at: HeldAt,
        cell: CellLocator,
        round: CareId,
        ticket: CareRequestId,
    ) -> Result<BoundRequest<'held>, Error> {
        let original = self.locked(held)?.original(at)?;
        let binding = original.care().ok_or(Error::Scope)?;
        if original.cell.id() != cell.id() || binding.request != ticket {
            return Err(Error::Scope);
        }
        let active = ticket.active(held, at, cell.id(), round)?;
        cell.check_maintenance_control(held, round, active.duty.current().physical())?;
        Ok(BoundRequest {
            active,
            binding,
            cell,
            turn: FlatTurn::new(held),
        })
    }

    pub(super) fn takeover_held(
        &self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        cell: CellLocator,
        round: CareId,
        ticket: CareRequestId,
        proposed: ControlObservation,
    ) -> Result<(), Error> {
        let active = self.active_request(held, at, cell, round, ticket)?.active;
        let Duty::Pact(Pact::Original { current, successor }) = active.duty else {
            return Err(Error::Scope);
        };
        if proposed != successor {
            return Err(Error::Scope);
        }
        cell.takeover_maintenance(held, round, current.physical(), successor.physical())?;
        ticket.record_takeover(held, active, successor);
        Ok(())
    }

    pub(super) fn check_controlled_exit<'held>(
        &self,
        held: &mut TurnAccess<'held>,
        at: HeldAt,
        cell: CellLocator,
        round: CareId,
        after: Option<UseId>,
        ticket: CareRequestId,
        control: CareControl,
        result: CareResult,
    ) -> Result<PreparedExit<'held>, Error> {
        if let Some(ordinary) = control.ordinary_holding() {
            self.check_right(held, at, ordinary.reference(), FlatRight::Maintain)?;
        } else {
            let (holding, issue) = control
                .recovery_holding()
                .expect("recovery maintenance control");
            self.check_recovery_maintenance_access_locked(held, at, &holding, issue)?;
        }
        let request = self.active_request(held, at, cell, round, ticket)?;
        if request.active.duty.current() != control.reference() {
            return Err(Error::Scope);
        }
        request.prepare_exit(held, after, result)
    }

    pub(super) fn finish_request<'held>(
        &self,
        held: &mut TurnAccess<'held>,
        exit: PreparedExit<'held>,
    ) {
        let PreparedExit {
            ticket,
            control,
            receipt,
            ..
        } = exit;
        let original = self
            .locked(held)
            .expect("original Flat locked")
            .original_mut(receipt.held)
            .expect("preflighted Holding");
        let binding = original.finish_care();
        assert_eq!(binding.request, ticket);
        assert!(binding.receiver.is_none());
        ticket.finish(held, control, receipt);
    }

    pub(super) fn finish_controlled_exit(
        &self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        cell: CellLocator,
        round: CareId,
        after: Option<UseId>,
        ticket: CareRequestId,
        control: CareControl,
        result: CareResult,
    ) -> Result<(), Error> {
        let prepared =
            self.check_controlled_exit(held, at, cell, round, after, ticket, control, result)?;
        Self::commit_cell_exit(held, cell, &prepared)?;
        self.finish_request(held, prepared);
        Ok(())
    }

    pub(super) fn check_settlement<'held>(
        &self,
        held: &mut TurnAccess<'held>,
        at: HeldAt,
        cell: CellLocator,
        round: CareId,
        after: Option<UseId>,
        ticket: CareRequestId,
        authority: Settlement,
    ) -> Result<PreparedExit<'held>, Error> {
        match authority {
            Settlement::Delete(delete) => {
                delete.check_accepted(held, self.id)?;
                self.locked(held)?.check_retirement_cursor(at)?;
            }
            Settlement::CandidateWithdrawal(delete) => {
                let state = self.locked(held)?;
                let owner = state.recovery_return()?;
                let (_, holding) = state.content_and_holding(at)?;
                if holding.disposition() != super::Residence::Candidate {
                    return Err(Error::Scope);
                }
                delete.check_recovery_withdrawal(held, self.id, owner)?;
            }
        }
        self.active_request(held, at, cell, round, ticket)?
            .prepare_exit(held, after, CareResult::Released)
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
