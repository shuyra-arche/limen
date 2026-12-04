//! Flat maintenance admission and its concrete protected transitions.

use limen_treaty::model::{ByteRange, PageRange};

use crate::{
    basis::{
        cell::{
            AccessCursor, AccessId, CellOrigin, CellRef, CellReturn, ControlRef, MaintenanceExit,
            MaintenanceId, MaintenanceMode, MaintenancePhase, maintenance::access::AccessSpec,
        },
        pend::{BranchRevoker, DirectSlot, HOLDING_TURNS, HoldingAccess, HoldingLocator},
    },
    metal::{
        memory::access::treaty::ram::synchronize_coherent,
        sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
    },
};

use super::{
    Error, Flat, FlatIssuer, FlatPermit, FlatRight, HeldAt, holding::reference::HoldingPlan,
};

pub(super) mod control;
use control::ControlObservation;
pub use control::MaintenanceControl;
pub(crate) use control::maintenance_successor;
mod copy;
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

/// The checked logical exit of an exact physical boundary. It is consumed
/// under the same uninterrupted Turn, also for multi-input conversion.
pub(super) struct PreparedExit<'held> {
    ticket: MaintenanceRequestId,
    receipt: MaintenanceReceipt,
    turn: core::marker::PhantomData<&'held mut ()>,
}

#[derive(Clone, Copy)]
struct ObservedSlice {
    held: HeldAt,
    round: MaintenanceId,
    after: Option<AccessId>,
    control: ControlRef,
    authority: &'static CellOrigin,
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
pub struct MaintenanceSlice<C = HoldingAccess<FlatPermit>> {
    pub held: HeldAt,
    pub round: MaintenanceId,
    pub after: Option<AccessId>,
    pub control: C,
    pub authority: &'static CellOrigin,
    pub range: ByteRange,
}

impl<C: Into<MaintenanceControl>> MaintenanceSlice<C> {
    fn observe_control(self) -> (ObservedSlice, MaintenanceControl) {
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
    ticket: MaintenanceRequestId,
    current: impl Into<MaintenanceControl>,
) -> Result<(), Error> {
    ticket.cancel_offer(current.into().reference())
}

/// Flat, Cell, request, and two independently installed grants.
pub(crate) const PAIR_MAINTENANCE_TURNS: usize = 3 + 2 * HOLDING_TURNS;

impl Flat {
    fn ordinary_controllers(
        &self,
        held: &mut TurnAccess<'_>,
        expected: HeldAt,
        current: HoldingAccess<FlatPermit>,
        successor: HoldingLocator<FlatPermit>,
    ) -> Result<(ControlObservation, ControlObservation), Error> {
        if expected.flat != self.id {
            return Err(Error::Scope);
        }
        let state = self.locked(held)?;
        state.check_ordinary()?;
        state.check_open()?;
        self.check_right(held, expected, current.reference(), FlatRight::Maintain)?;
        self.check_right(held, expected, successor, FlatRight::Maintain)?;
        Ok((
            control::ordinary(current.reference()),
            control::ordinary(successor),
        ))
    }

    pub(crate) fn offer_maintenance_held(
        &self,
        original: HoldingPlan,
        held: &mut TurnAccess<'_>,
        maintenance: MaintenanceMode,
        current: HoldingAccess<FlatPermit>,
        successor: HoldingLocator<FlatPermit>,
        request: &'static MaintenanceRequest,
    ) -> Result<MaintenanceRequestId, Error> {
        let cell = original.cell(held)?;
        let expected = original.at();
        let (current, successor) = self.ordinary_controllers(held, expected, current, successor)?;
        Ok(request.offer(held, expected, cell.id(), maintenance, current, successor)?)
    }

    pub(crate) fn begin_maintenance_held(
        &self,
        original: HoldingPlan,
        held: &mut TurnAccess<'_>,
        ticket: MaintenanceRequestId,
        current: HoldingAccess<FlatPermit>,
        successor: HoldingLocator<FlatPermit>,
    ) -> Result<MaintenanceId, Error> {
        let cell = original.cell(held)?;
        let expected = original.at();
        let (current, successor) = self.ordinary_controllers(held, expected, current, successor)?;
        self.begin_consented(held, expected, cell, ticket, current, successor)
    }
}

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

    pub(super) fn check_exit<'held>(
        &self,
        held: &mut TurnAccess<'held>,
        at: HeldAt,
        cell: CellRef,
        round: MaintenanceId,
        after: Option<AccessId>,
        ticket: MaintenanceRequestId,
        control: Option<ControlObservation>,
        result: MaintenanceResult,
    ) -> Result<PreparedExit<'held>, Error> {
        let active = self.active_request(held, at, cell, round, ticket)?;
        if control.is_some_and(|current| active.control.current() != current) {
            return Err(Error::Scope);
        }
        if self
            .locked(held)?
            .original(at)?
            .maintenance
            .expect("active binding")
            .receiver
            .is_some()
        {
            return Err(Error::Conflict);
        }
        cell.check_maintenance_exit(held, round, after)?;
        Ok(PreparedExit {
            ticket,
            receipt: active.receipt(after, result),
            turn: core::marker::PhantomData,
        })
    }

    pub(super) fn finish_request<'held>(
        &self,
        held: &mut TurnAccess<'held>,
        exit: PreparedExit<'held>,
    ) {
        let PreparedExit {
            ticket, receipt, ..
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
        ticket.finish(held, receipt);
    }

    pub(super) fn finish_maintenance_held(
        &self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        cell: CellRef,
        round: MaintenanceId,
        after: Option<AccessId>,
        ticket: MaintenanceRequestId,
        control: Option<ControlObservation>,
        result: MaintenanceResult,
    ) -> Result<(), Error> {
        let prepared = self.check_exit(held, at, cell, round, after, ticket, control, result)?;
        let exit = match result {
            MaintenanceResult::Opened => MaintenanceExit::Open,
            MaintenanceResult::Released | MaintenanceResult::Converted => MaintenanceExit::Shut,
        };
        cell.finish_maintenance_exit(held, round, after, exit)?;
        self.finish_request(held, prepared);
        Ok(())
    }

    /// Prepay one exact request with a separate live successor root.
    /// The successor must accept this specific offer before freeze.
    pub fn prepare_maintenance(
        &self,
        expected: HeldAt,
        maintenance: MaintenanceMode,
        current: HoldingAccess<FlatPermit>,
        successor: HoldingLocator<FlatPermit>,
        request: &'static MaintenanceRequest,
        mode: TurnMode,
    ) -> Result<MaintenanceRequestId, Error> {
        let original = self.prepare_holding(expected)?;
        let mut work = TurnWorkspace::<PAIR_MAINTENANCE_TURNS>::new();
        let mut plan = work.plan();
        original.plan(&mut plan);
        current.plan(&mut plan)?;
        successor.plan(&mut plan)?;
        request.plan(&mut plan);
        plan.acquire(mode, |held| {
            self.offer_maintenance_held(original, held, maintenance, current, successor, request)
        })?
    }

    pub fn accept_maintenance(
        &self,
        expected: HeldAt,
        ticket: MaintenanceRequestId,
        successor: HoldingAccess<FlatPermit>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.with_holding_plan::<{ 3 + HOLDING_TURNS }, _>(
            expected,
            mode,
            |plan| {
                successor.plan(plan)?;
                ticket.plan(plan);
                Ok(())
            },
            |held, cell| {
                let state = self.locked(held)?;
                state.check_ordinary()?;
                state.check_open()?;
                self.check_right(held, expected, successor.reference(), FlatRight::Maintain)?;
                Ok(ticket.accept(
                    held,
                    expected,
                    cell.id(),
                    control::ordinary(successor.reference()),
                )?)
            },
        )
    }

    /// Freeze one complete Holding only with its original accepted request
    /// and both still-live roots. The Cell retains the drain independently.
    pub fn begin_maintenance(
        &self,
        expected: HeldAt,
        ticket: MaintenanceRequestId,
        current: HoldingAccess<FlatPermit>,
        mode: TurnMode,
    ) -> Result<MaintenanceId, Error> {
        let successor = control::maintenance_successor(ticket)?;
        let original = self.prepare_holding(expected)?;
        let mut work = TurnWorkspace::<PAIR_MAINTENANCE_TURNS>::new();
        let mut plan = work.plan();
        original.plan(&mut plan);
        current.plan(&mut plan)?;
        successor.plan(&mut plan)?;
        ticket.plan(&mut plan);
        plan.acquire(mode, |held| {
            self.begin_maintenance_held(original, held, ticket, current, successor)
        })?
    }

    /// Consume the pre-accepted succession only when the original round
    /// has no work in its exclusive access phase.
    pub fn takeover_maintenance(
        &self,
        expected: HeldAt,
        id: MaintenanceId,
        ticket: MaintenanceRequestId,
        successor: HoldingAccess<FlatPermit>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.with_holding_plan::<{ 3 + HOLDING_TURNS }, _>(
            expected,
            mode,
            |plan| {
                successor.plan(plan)?;
                ticket.plan(plan);
                Ok(())
            },
            |held, cell| {
                let state = self.locked(held)?;
                state.check_ordinary()?;
                self.check_right(held, expected, successor.reference(), FlatRight::Maintain)?;
                self.takeover_held(
                    held,
                    expected,
                    cell,
                    id,
                    ticket,
                    control::ordinary(successor.reference()),
                )
            },
        )
    }

    pub fn maintenance_phase(
        &self,
        expected: HeldAt,
        id: MaintenanceId,
        mode: TurnMode,
    ) -> Result<MaintenancePhase, Error> {
        self.with_holding(expected, mode, |held, cell| {
            Ok(cell.maintenance_phase(held, id)?)
        })
    }

    /// Capture the Cell's exact round through the original Holding.
    pub fn observe_quiescence(
        &self,
        expected: HeldAt,
        id: MaintenanceId,
        after: Option<AccessId>,
        mode: TurnMode,
    ) -> Result<crate::basis::cell::MaintenanceObservation, Error> {
        self.with_holding(expected, mode, |held, cell| {
            Ok(cell.quiescence_observation(held, id, after)?)
        })
    }

    /// Reacquire the single original Draining cursor, including after
    /// the discovery worker was interrupted. No new access is issued.
    pub fn maintenance_accesses(
        &self,
        expected: HeldAt,
        id: MaintenanceId,
        mode: TurnMode,
    ) -> Result<AccessCursor, Error> {
        self.with_holding(expected, mode, |held, cell| {
            cell.maintenance_phase(held, id)?;
            Ok(AccessCursor::maintaining(id, cell.slot(), held)?)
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
    pub unsafe fn advance_maintenance(
        &self,
        expected: HeldAt,
        id: MaintenanceId,
        mode: TurnMode,
    ) -> Result<MaintenancePhase, Error> {
        let (phase, synchronize) = self.with_holding(expected, mode, |held, cell| {
            let phase = cell.maintenance_phase(held, id)?;
            if matches!(phase, MaintenancePhase::Draining { .. }) {
                return Ok((cell.advance_drain(held, id)?, false));
            }
            Ok((
                phase,
                matches!(phase, MaintenancePhase::Synchronizing { .. }),
            ))
        })?;
        if !synchronize {
            return Ok(phase);
        }
        let MaintenancePhase::Synchronizing { after } = phase else {
            unreachable!("original visibility boundary");
        };
        synchronize_coherent();
        self.with_holding(expected, mode, |held, cell| {
            Ok(unsafe { cell.finish_synchronization(held, id, after) }?)
        })
    }

    /// Reopen only the original synchronized round on the exact live
    /// Holding in an Open Flat. Existing grants are not reissued.
    pub fn open_maintained(
        &self,
        expected: HeldAt,
        id: MaintenanceId,
        after: Option<AccessId>,
        ticket: MaintenanceRequestId,
        current: HoldingAccess<FlatPermit>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.with_holding_plan::<{ 3 + HOLDING_TURNS }, _>(
            expected,
            mode,
            |plan| {
                ticket.plan(plan);
                current.plan(plan)?;
                Ok(())
            },
            |held, cell| {
                let state = self.locked(held)?;
                state.check_ordinary()?;
                state.check_open()?;
                self.check_right(held, expected, current.reference(), FlatRight::Maintain)?;
                self.finish_maintenance_held(
                    held,
                    expected,
                    cell,
                    id,
                    after,
                    ticket,
                    Some(control::ordinary(current.reference())),
                    MaintenanceResult::Opened,
                )
            },
        )
    }

    /// Release this exact synchronized round to the original prepaid
    /// return owner. An already Shutting Flat can use this exit without
    /// reopening ordinary admission.
    pub fn release_maintained(
        &self,
        expected: HeldAt,
        id: MaintenanceId,
        after: Option<AccessId>,
        ticket: MaintenanceRequestId,
        current: HoldingAccess<FlatPermit>,
        release: HoldingAccess<FlatPermit>,
        receiver: &'static CellReturn,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.with_holding_plan::<{ 4 + 2 * HOLDING_TURNS }, _>(
            expected,
            mode,
            |plan| {
                ticket.plan(plan);
                current.plan(plan)?;
                release.plan(plan)?;
                receiver.plan(plan);
                Ok(())
            },
            |held, cell| {
                let state = self.locked(held)?;
                state.check_ordinary()?;
                self.check_right(held, expected, current.reference(), FlatRight::Maintain)?;
                self.check_right(held, expected, release.reference(), FlatRight::Release)?;
                receiver.check_empty(held)?;
                self.finish_maintenance_held(
                    held,
                    expected,
                    cell,
                    id,
                    after,
                    ticket,
                    Some(control::ordinary(current.reference())),
                    MaintenanceResult::Released,
                )?;
                let state = self.locked(held)?;
                let disposition = state.remove(expected);
                receiver.receive(held, disposition);
                Ok(())
            },
        )
    }
}

impl FlatIssuer {
    /// Publish a narrower maintenance grant under the original live grant.
    /// The recipient obtains one independent holding. Revoking an ancestor
    /// still closes the whole descendant chain.
    pub fn derive_maintenance(
        &self,
        flat: &Flat,
        source: HoldingAccess<FlatPermit>,
        receiver: &'static DirectSlot<FlatPermit>,
        range: PageRange,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<FlatPermit>, BranchRevoker), Error> {
        let mut work = TurnWorkspace::<{ HOLDING_TURNS + 3 }>::new();
        let mut plan = work.plan();
        self.plan_maintenance_delivery(flat, &mut plan);
        source.plan(&mut plan)?;
        receiver.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            let permit = self.check_maintenance_delivery(flat, held, source)?;
            permit.verify_range(flat.id, range, FlatRight::Maintain)?;
            Ok(receiver.derive(held, source, FlatPermit { range, ..permit })?)
        })?
    }

    pub(crate) fn plan_maintenance_delivery<'a>(
        &self,
        flat: &'a Flat,
        plan: &mut TurnPlan<'a, '_>,
    ) {
        let _ = plan.insert(&flat.slot.state);
    }

    pub(crate) fn check_maintenance_delivery(
        &self,
        flat: &Flat,
        held: &mut TurnAccess<'_>,
        source: HoldingAccess<FlatPermit>,
    ) -> Result<FlatPermit, Error> {
        let state = flat.locked(held)?;
        state.check_open()?;
        state.check_ordinary()?;
        let permit = source.resolve(held)?;
        if self.flat != flat.id || permit.flat != flat.id || permit.right != FlatRight::Maintain {
            return Err(Error::Scope);
        }
        Ok(permit)
    }
}
