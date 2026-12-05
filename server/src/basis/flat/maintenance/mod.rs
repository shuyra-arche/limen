//! Flat maintenance admission and its concrete protected transitions.

use limen_treaty::model::ByteRange;

use crate::{
    basis::{
        cell::{
            AccessId, CellOrigin, CellRef, ControlRef, MaintenanceExit, MaintenanceId,
            MaintenanceMode, PreparationSource, maintenance::access::AccessSpec,
        },
        pend::{HOLDING_TURNS, HoldingAccess},
    },
    metal::sync::treaty::TurnAccess,
};

use super::{Error, Flat, FlatPermit, FlatRight, HeldAt};

pub(super) mod control;
use control::ControlObservation;
pub use control::MaintenanceControl;
pub(crate) use control::maintenance_successor;
mod copy;
mod ordinary;
mod receiver;
pub(super) mod request;
mod resident;
mod zero;
pub use copy::MaintenanceCopy;
#[cfg(test)]
pub(crate) use copy::while_copy_executing;
pub use receiver::{MaintenanceOutcome, MaintenanceReceiver};
use request::{Active, Control};
pub use request::{
    MaintenanceReceipt, MaintenanceRequest, MaintenanceRequestId, MaintenanceRequestState,
    MaintenanceResult,
};
pub use zero::MaintenanceZero;

#[derive(Clone, Copy)]
pub(super) struct MaintenanceBinding {
    request: MaintenanceRequestId,
    receiver: Option<MaintenanceReceiver>,
}

impl MaintenanceBinding {
    pub(super) fn new(request: MaintenanceRequestId) -> Self {
        Self {
            request,
            receiver: None,
        }
    }

    pub(super) fn request(self) -> MaintenanceRequestId {
        self.request
    }

    pub(super) fn receiver(self) -> Option<MaintenanceReceiver> {
        self.receiver
    }

    fn attach(&mut self, receiver: MaintenanceReceiver) {
        assert!(self.receiver.is_none(), "original empty receiver edge");
        self.receiver = Some(receiver);
    }

    fn detach(&mut self, receiver: MaintenanceReceiver) {
        assert!(self.receiver == Some(receiver), "original receiver edge");
        self.receiver = None;
    }
}

pub(super) enum Settlement {
    Delete(super::FlatDelete),
    CandidateWithdrawal(super::FlatDelete),
}

/// The checked logical exit of an exact physical boundary. It is consumed
/// under the same uninterrupted Turn, also for multi-input conversion.
pub(super) struct PreparedExit<'held> {
    ticket: MaintenanceRequestId,
    control: ControlObservation,
    receipt: MaintenanceReceipt,
    turn: core::marker::PhantomData<&'held mut ()>,
}

#[derive(Clone, Copy)]
struct ObservedSlice {
    held: HeldAt,
    round: MaintenanceId,
    after: Option<AccessId>,
    control: ControlRef,
    authority: PreparationSource,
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
pub struct MaintenanceSlice<C = HoldingAccess<FlatPermit>, A = &'static CellOrigin> {
    pub held: HeldAt,
    pub round: MaintenanceId,
    pub after: Option<AccessId>,
    pub control: C,
    pub authority: A,
    pub range: ByteRange,
}

impl<C: Into<MaintenanceControl>, A: Into<PreparationSource>> MaintenanceSlice<C, A> {
    fn observe_control(self) -> (ObservedSlice, MaintenanceControl) {
        let control = self.control.into();
        let observed = ObservedSlice {
            held: self.held,
            round: self.round,
            after: self.after,
            control: control.reference().physical(),
            authority: self.authority.into(),
            range: self.range,
        };
        (observed, control)
    }
}

/// Withdraw an unbegun consent by its original controller. Offer identity
/// survives revocation of the grant or retirement of the original Holding.
pub fn cancel_maintenance_offer(
    ticket: MaintenanceRequestId,
    current: impl Into<MaintenanceControl>,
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
        if self.locked(held)?.original(at)?.maintenance.is_some() {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    pub(super) fn bind_request(
        &self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        request: MaintenanceRequestId,
    ) {
        let original = self
            .locked(held)
            .expect("original Flat locked")
            .original_mut(at)
            .expect("preflighted Holding");
        assert!(original.maintenance.is_none());
        original.maintenance = Some(MaintenanceBinding::new(request));
    }

    pub(super) fn begin_consented(
        &self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        cell: CellRef,
        ticket: MaintenanceRequestId,
        current: ControlObservation,
        successor: ControlObservation,
    ) -> Result<MaintenanceId, Error> {
        let offer = ticket.consented_offer(held, at, cell.id(), current, successor)?;
        self.check_unmaintained(held, at)?;
        let round = cell.begin_maintenance(held, offer.mode, current.physical())?;
        self.bind_request(held, at, ticket);
        ticket.start(held, offer, round);
        Ok(round)
    }

    fn active_request(
        &self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        cell: CellRef,
        round: MaintenanceId,
        ticket: MaintenanceRequestId,
    ) -> Result<Active, Error> {
        let state = self.locked(held)?;
        let original = state.original(at)?;
        if original.cell.id() != cell.id()
            || original
                .maintenance
                .is_none_or(|binding| binding.request != ticket)
        {
            return Err(Error::Scope);
        }
        let active = ticket.active(held, at, cell.id(), round)?;
        cell.check_maintenance_control(held, round, active.control.current().physical())?;
        Ok(active)
    }

    pub(super) fn takeover_held(
        &self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        cell: CellRef,
        round: MaintenanceId,
        ticket: MaintenanceRequestId,
        proposed: ControlObservation,
    ) -> Result<(), Error> {
        let active = self.active_request(held, at, cell, round, ticket)?;
        let Control::Consented { current, successor } = active.control else {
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
        cell: CellRef,
        round: MaintenanceId,
        after: Option<AccessId>,
        ticket: MaintenanceRequestId,
        control: MaintenanceControl,
        result: MaintenanceResult,
    ) -> Result<PreparedExit<'held>, Error> {
        if let Some(ordinary) = control.ordinary_holding() {
            self.check_right(held, at, ordinary.reference(), FlatRight::Maintain)?;
        } else {
            let (holding, issue) = control
                .recovery_holding()
                .expect("recovery maintenance control");
            self.check_recovery_maintenance_access_locked(held, at, &holding, issue)?;
        }
        let active = self.active_request(held, at, cell, round, ticket)?;
        if active.control.current() != control.reference() {
            return Err(Error::Scope);
        }
        self.prepare_exit(held, cell, active, ticket, after, result)
    }

    fn prepare_exit<'held>(
        &self,
        held: &mut TurnAccess<'held>,
        cell: CellRef,
        active: Active,
        ticket: MaintenanceRequestId,
        after: Option<AccessId>,
        result: MaintenanceResult,
    ) -> Result<PreparedExit<'held>, Error> {
        let receipt = active.receipt(after, result);
        if self
            .locked(held)?
            .original(receipt.held)?
            .maintenance
            .expect("active binding")
            .receiver
            .is_some()
        {
            return Err(Error::Conflict);
        }
        cell.check_maintenance_exit(held, receipt.round, after)?;
        Ok(PreparedExit {
            ticket,
            control: active.control.current(),
            receipt,
            turn: core::marker::PhantomData,
        })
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
        let binding = original
            .maintenance
            .take()
            .expect("preflighted maintenance binding");
        assert_eq!(binding.request, ticket);
        assert!(binding.receiver.is_none());
        ticket.finish(held, control, receipt);
    }

    pub(super) fn finish_controlled_exit(
        &self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        cell: CellRef,
        round: MaintenanceId,
        after: Option<AccessId>,
        ticket: MaintenanceRequestId,
        control: MaintenanceControl,
        result: MaintenanceResult,
    ) -> Result<(), Error> {
        let prepared =
            self.check_controlled_exit(held, at, cell, round, after, ticket, control, result)?;
        self.commit_exit(held, cell, prepared)
    }

    pub(super) fn finish_settlement(
        &self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        cell: CellRef,
        round: MaintenanceId,
        after: Option<AccessId>,
        ticket: MaintenanceRequestId,
        authority: Settlement,
    ) -> Result<(), Error> {
        match authority {
            Settlement::Delete(delete) => {
                delete.check_accepted(held, self.id)?;
                self.locked(held)?.check_retirement_cursor(at)?;
            }
            Settlement::CandidateWithdrawal(delete) => {
                let state = self.locked(held)?;
                let owner = state.recovery_return()?;
                let (_, holding) = state.content_and_holding(at)?;
                if holding.disposition() != super::ContentDisposition::Candidate {
                    return Err(Error::Scope);
                }
                delete.check_recovery_withdrawal(held, self.id, owner)?;
            }
        }
        let active = self.active_request(held, at, cell, round, ticket)?;
        let prepared = self.prepare_exit(
            held,
            cell,
            active,
            ticket,
            after,
            MaintenanceResult::Released,
        )?;
        self.commit_exit(held, cell, prepared)
    }

    fn commit_exit<'held>(
        &self,
        held: &mut TurnAccess<'held>,
        cell: CellRef,
        prepared: PreparedExit<'held>,
    ) -> Result<(), Error> {
        let MaintenanceReceipt {
            round,
            after,
            result,
            ..
        } = prepared.receipt;
        let exit = match result {
            MaintenanceResult::Opened => MaintenanceExit::Open,
            MaintenanceResult::Released | MaintenanceResult::Converted => MaintenanceExit::Shut,
        };
        cell.finish_maintenance_exit(held, round, after, exit)?;
        self.finish_request(held, prepared);
        Ok(())
    }
}
