//! Flat maintenance admission and its concrete protected transitions.

use super::*;

/// Flat, Cell, request, and two independently installed grants.
pub(in crate::basis) const PAIR_MAINTENANCE_TURNS: usize = 3 + 2 * HOLDING_TURNS;

pub(in crate::basis) struct HoldingTurn<'a> {
    flat: &'a Flat,
    expected: HeldAt,
    cell: CellRef,
}

impl<'a> HoldingTurn<'a> {
    pub(in crate::basis) fn plan(&self, plan: &mut TurnPlan<'a, '_>) {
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

    pub(in crate::basis) fn offer_maintenance_held(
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
            current,
            successor,
        )?)
    }

    pub(in crate::basis) fn begin_maintenance_held(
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
        Ok(cell.begin_maintenance(held, self.expected, ticket, current)?)
    }
}

impl Flat {
    pub(in crate::basis) fn prepare_holding(
        &self,
        expected: HeldAt,
    ) -> Result<HoldingTurn<'_>, Error> {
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
                Ok(ticket.accept(held, expected, cell.id(), successor)?)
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
        let successor = ticket.successor()?;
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
                Ok(cell.takeover_maintenance(held, expected, id, ticket, successor)?)
            },
        )
    }
}

#[cfg(limen_cooperative)]
impl FlatIssuer {
    pub(in crate::basis) fn plan_maintenance_delivery<'a>(
        &self,
        flat: &'a Flat,
        plan: &mut TurnPlan<'a, '_>,
    ) {
        let _ = plan.insert(&flat.slot.state);
    }

    pub(in crate::basis) fn check_maintenance_delivery(
        &self,
        flat: &Flat,
        held: &mut TurnAccess<'_>,
        source: HoldingAccess<FlatPermit>,
    ) -> Result<(), Error> {
        let state = flat.locked(held)?;
        state.check_open()?;
        state.check_ordinary()?;
        let permit = source.resolve(held)?;
        if self.flat != flat.id || permit.flat != flat.id || permit.right != FlatRight::Maintain {
            return Err(Error::Scope);
        }
        Ok(())
    }
}
