//! Ordinary Holding maintenance admission, control and release.
use super::{
    ControlObservation, Error, Flat, FlatPermit, FlatRight, HeldAt, MaintenanceId, MaintenanceMode,
    MaintenanceRequest, MaintenanceRequestId, MaintenanceResult, PAIR_MAINTENANCE_TURNS, control,
};
use crate::basis::{
    cell::{AccessId, CellReturn},
    flat::holding::reference::HoldingPlan,
    pend::{HOLDING_PINS, HOLDING_TURNS, HoldingAccess, HoldingLocator},
};
use crate::metal::sync::treaty::{TurnAccess, TurnMode, TurnWorkspace};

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
        let mut pins = [const { None }; 2 * HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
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
        self.with_holding_plan::<{ 3 + HOLDING_TURNS }, HOLDING_PINS, _>(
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
        let mut pins = [const { None }; 2 * HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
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
        self.with_holding_plan::<{ 3 + HOLDING_TURNS }, HOLDING_PINS, _>(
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
        self.with_holding_plan::<{ 3 + HOLDING_TURNS }, HOLDING_PINS, _>(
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
                self.finish_controlled_exit(
                    held,
                    expected,
                    cell,
                    id,
                    after,
                    ticket,
                    current.into(),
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
        self.with_holding_plan::<{ 4 + 2 * HOLDING_TURNS }, { 2 * HOLDING_PINS }, _>(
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
                self.check_right(held, expected, release.reference(), FlatRight::Release)?;
                let prepaid = self.locked(held)?.original(expected)?.cell.prepaid_return();
                receiver.check_disposition(held, cell.id(), prepaid)?;
                self.finish_controlled_exit(
                    held,
                    expected,
                    cell,
                    id,
                    after,
                    ticket,
                    current.into(),
                    MaintenanceResult::Released,
                )?;
                let state = self.locked(held)?;
                let disposition = state.remove(expected);
                receiver.receive_disposition(held, disposition);
                Ok(())
            },
        )
    }
}
