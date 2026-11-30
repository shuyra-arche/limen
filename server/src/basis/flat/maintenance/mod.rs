//! Flat maintenance admission and its concrete protected transitions.

use super::*;

mod access;
pub(super) mod control;
use control::ControlObservation;
mod copy;
pub(super) mod request;
use access::ObservedSlice;
pub use access::{MaintenanceAccess, MaintenanceOutcome, MaintenanceReceiver};
pub use copy::MaintenanceCopy;
#[cfg(test)]
pub(crate) use copy::while_copy_executing;
use request::{Active, Control};
pub use request::{
    MaintenanceReceipt, MaintenanceRequest, MaintenanceRequestId, MaintenanceRequestState,
    MaintenanceResult,
};

/// An exact held boundary and independently authorized byte range.
#[derive(Clone, Copy)]
pub struct MaintenanceSlice<C = HoldingAccess<FlatPermit>> {
    pub held: HeldAt,
    pub round: MaintenanceId,
    pub after: Option<AccessId>,
    pub control: C,
    pub authority: &'static CellConstruction,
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
) -> Result<(), cell::Error> {
    ticket.cancel_offer(current.into().reference())
}

/// Flat, Cell, request, and two independently installed grants.
pub(crate) const PAIR_MAINTENANCE_TURNS: usize = 3 + 2 * HOLDING_TURNS;

pub(crate) struct HoldingTurn<'a> {
    flat: &'a Flat,
    expected: HeldAt,
    cell: CellRef,
}

impl<'a> HoldingTurn<'a> {
    pub(crate) fn plan(&self, plan: &mut TurnPlan<'a, '_>) {
        let _ = plan.insert(&self.flat.slot.state);
        self.cell.slot().plan(plan);
    }

    pub(super) fn cell(&self, held: &mut TurnAccess<'_>) -> Result<CellRef, Error> {
        let state = self.flat.locked(held)?;
        if state.original(self.expected)?.cell.id() != self.cell.id() {
            return Err(Error::Scope);
        }
        Ok(self.cell)
    }

    pub(crate) fn offer_maintenance_held(
        &self,
        held: &mut TurnAccess<'_>,
        maintenance: MaintenanceMode,
        current: HoldingAccess<FlatPermit>,
        successor: HoldingLocator<FlatPermit>,
        request: &'static MaintenanceRequest,
    ) -> Result<MaintenanceRequestId, Error> {
        let cell = self.cell(held)?;
        self.flat.check_right(
            held,
            self.expected,
            current.reference(),
            FlatRight::Maintain,
            true,
        )?;
        self.flat
            .check_right(held, self.expected, successor, FlatRight::Maintain, true)?;
        Ok(request.offer(
            held,
            self.expected,
            cell.id(),
            maintenance,
            control::ordinary(current.reference()),
            control::ordinary(successor),
        )?)
    }

    pub(crate) fn begin_maintenance_held(
        &self,
        held: &mut TurnAccess<'_>,
        ticket: MaintenanceRequestId,
        current: HoldingAccess<FlatPermit>,
        successor: HoldingLocator<FlatPermit>,
    ) -> Result<MaintenanceId, Error> {
        let cell = self.cell(held)?;
        self.flat.check_right(
            held,
            self.expected,
            current.reference(),
            FlatRight::Maintain,
            true,
        )?;
        self.flat
            .check_right(held, self.expected, successor, FlatRight::Maintain, true)?;
        self.flat.begin_consented(
            held,
            self.expected,
            cell,
            ticket,
            control::ordinary(current.reference()),
            control::ordinary(successor),
        )
    }
}

impl Flat {
    pub(super) fn check_unmaintained(
        &self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
    ) -> Result<(), Error> {
        if self.locked(held)?.original(at)?.maintenance.is_some() {
            return Err(cell::Error::Access.into());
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
        original.maintenance = Some(MaintenanceBinding {
            request,
            receiver: None,
        });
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
        let offer = ticket.ready(held, at, cell.id(), current, successor)?;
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
            return Err(cell::Error::Scope.into());
        }
        Ok(ticket.active(held, at, cell.id(), round)?)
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
            return Err(cell::Error::Scope.into());
        };
        if proposed != successor {
            return Err(cell::Error::Scope.into());
        }
        cell.takeover_maintenance(held, round, current.physical(), successor.physical())?;
        ticket.record_takeover(held, successor);
        Ok(())
    }

    pub(super) fn check_exit(
        &self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        cell: CellRef,
        round: MaintenanceId,
        after: Option<AccessId>,
        ticket: MaintenanceRequestId,
        control: Option<ControlObservation>,
    ) -> Result<Active, Error> {
        let active = self.active_request(held, at, cell, round, ticket)?;
        if let Some(control) = control {
            if active.control.current() != control {
                return Err(cell::Error::Scope.into());
            }
            cell.check_maintenance_control(held, round, control.physical())?;
        }
        if self
            .locked(held)?
            .original(at)?
            .maintenance
            .expect("active binding")
            .receiver
            .is_some()
        {
            return Err(cell::Error::Access.into());
        }
        cell.check_maintenance_exit(held, round, after)?;
        Ok(active)
    }

    pub(super) fn finish_request(
        &self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        ticket: MaintenanceRequestId,
        active: Active,
        after: Option<AccessId>,
        result: MaintenanceResult,
    ) {
        let original = self
            .locked(held)
            .expect("original Flat locked")
            .original_mut(at)
            .expect("preflighted Holding");
        let binding = original
            .maintenance
            .take()
            .expect("preflighted maintenance binding");
        assert_eq!(binding.request, ticket);
        assert!(binding.receiver.is_none());
        ticket.finish(held, active, after, result);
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
        let active = self.check_exit(held, at, cell, round, after, ticket, control)?;
        let exit = match result {
            MaintenanceResult::Opened => MaintenanceExit::Open,
            MaintenanceResult::Released | MaintenanceResult::Converted => MaintenanceExit::Shut,
        };
        cell.commit_maintenance_exit(held, round, exit);
        self.finish_request(held, at, ticket, active, after, result);
        Ok(())
    }

    pub(crate) fn prepare_holding(&self, expected: HeldAt) -> Result<HoldingTurn<'_>, Error> {
        Ok(HoldingTurn {
            flat: self,
            expected,
            cell: self.reference(expected)?,
        })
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
            original.offer_maintenance_held(held, maintenance, current, successor, request)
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
                self.check_right(
                    held,
                    expected,
                    successor.reference(),
                    FlatRight::Maintain,
                    true,
                )?;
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
            original.begin_maintenance_held(held, ticket, current, successor)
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
                self.check_right(
                    held,
                    expected,
                    successor.reference(),
                    FlatRight::Maintain,
                    false,
                )?;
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
}

#[cfg(limen_cooperative)]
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
