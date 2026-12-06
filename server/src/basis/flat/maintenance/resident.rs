//! Read-only Resident maintenance under the original Recoverable issue.

use limen_treaty::model::PageRange;

use crate::{
    basis::{
        cell::{MaintenanceId, MaintenanceMode},
        pend::first_issue::{RECEIPT_PINS, RECEIPT_TURNS},
    },
    metal::sync::treaty::{TurnAccess, TurnMode},
};

use super::super::{
    ContentDisposition, Error, Flat, FlatDelete, HeldAt, MaintenanceControl, RecoveryHolding,
    RecoveryReference, RecoveryRole,
};
use super::{MaintenanceRequest, MaintenanceRequestId, control, request::Control};

impl Flat {
    fn resident_maintenance_range(
        &self,
        held: &mut TurnAccess<'_>,
        expected: HeldAt,
        open: bool,
    ) -> Result<PageRange, Error> {
        let state = self.locked(held)?;
        if open {
            state.check_open()?;
        }
        let holding = state.original(expected)?;
        if !holding
            .content
            .as_ref()
            .is_some_and(|content| matches!(content.disposition(), ContentDisposition::Resident(_)))
        {
            return Err(Error::Scope);
        }
        Ok(holding.range)
    }

    /// Offer a read-only round for the exact resident contents. Observing
    /// the settlement root does not supply its separate consent.
    pub fn prepare_resident_maintenance(
        &self,
        expected: HeldAt,
        current: &RecoveryHolding,
        successor: RecoveryReference,
        request: &'static MaintenanceRequest,
        mode: TurnMode,
    ) -> Result<MaintenanceRequestId, Error> {
        self.with_holding_plan::<{ 3 + 2 * RECEIPT_TURNS }, { 2 * RECEIPT_PINS }, _>(
            expected,
            mode,
            |plan| {
                current.plan(plan)?;
                successor.plan(plan)?;
                request.plan(plan);
                Ok(())
            },
            |held, cell| {
                let range = self.resident_maintenance_range(held, expected, true)?;
                let issue = self.check_recovery_role_locked(
                    held,
                    current,
                    RecoveryRole::CurrentMaintain,
                    range,
                )?;
                self.check_recovery_reference_locked(
                    held,
                    &successor,
                    RecoveryRole::SettlementMaintain,
                    range,
                )?;
                Ok(request.offer(
                    held,
                    expected,
                    cell.id(),
                    MaintenanceMode::ReadOnly,
                    MaintenanceControl::recovery(*current, issue).reference(),
                    control::recovery(successor, issue),
                )?)
            },
        )
    }

    pub fn accept_resident_maintenance(
        &self,
        expected: HeldAt,
        ticket: MaintenanceRequestId,
        successor: &RecoveryHolding,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.with_holding_plan::<{ 3 + RECEIPT_TURNS }, RECEIPT_PINS, _>(
            expected,
            mode,
            |plan| {
                successor.plan(plan)?;
                ticket.plan(plan);
                Ok(())
            },
            |held, cell| {
                let range = self.resident_maintenance_range(held, expected, true)?;
                let issue = self.check_recovery_role_locked(
                    held,
                    successor,
                    RecoveryRole::SettlementMaintain,
                    range,
                )?;
                Ok(ticket.accept(
                    held,
                    expected,
                    cell.id(),
                    MaintenanceControl::recovery(*successor, issue).reference(),
                )?)
            },
        )
    }

    pub fn begin_resident_maintenance(
        &self,
        expected: HeldAt,
        ticket: MaintenanceRequestId,
        current: &RecoveryHolding,
        mode: TurnMode,
    ) -> Result<MaintenanceId, Error> {
        let original = ticket.control_successor()?;
        let control::ControlObservation::Recovery(successor, original_issue) = original else {
            return Err(Error::Scope);
        };
        self.with_holding_plan::<{ 3 + 2 * RECEIPT_TURNS }, { 2 * RECEIPT_PINS }, _>(
            expected,
            mode,
            |plan| {
                current.plan(plan)?;
                successor.plan(plan)?;
                ticket.plan(plan);
                Ok(())
            },
            |held, cell| {
                let range = self.resident_maintenance_range(held, expected, true)?;
                let issue = self.check_recovery_role_locked(
                    held,
                    current,
                    RecoveryRole::CurrentMaintain,
                    range,
                )?;
                if issue != original_issue {
                    return Err(Error::Scope);
                }
                self.check_recovery_reference_locked(
                    held,
                    &successor,
                    RecoveryRole::SettlementMaintain,
                    range,
                )?;
                self.begin_consented(
                    held,
                    expected,
                    cell,
                    ticket,
                    MaintenanceControl::recovery(*current, issue).reference(),
                    original,
                )
            },
        )
    }

    /// An original consented round remains recoverable when the old
    /// controller exits or DELETE closes ordinary admission.
    pub fn takeover_resident_maintenance(
        &self,
        expected: HeldAt,
        round: MaintenanceId,
        ticket: MaintenanceRequestId,
        successor: &RecoveryHolding,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.with_holding_plan::<{ 3 + RECEIPT_TURNS }, RECEIPT_PINS, _>(
            expected,
            mode,
            |plan| {
                successor.plan(plan)?;
                ticket.plan(plan);
                Ok(())
            },
            |held, cell| {
                let range = self.resident_maintenance_range(held, expected, false)?;
                let issue = self.check_recovery_role_locked(
                    held,
                    successor,
                    RecoveryRole::SettlementMaintain,
                    range,
                )?;
                self.takeover_held(
                    held,
                    expected,
                    cell,
                    round,
                    ticket,
                    MaintenanceControl::recovery(*successor, issue).reference(),
                )
            },
        )
    }

    /// Start the original close's preservation round on its current
    /// Resident. This commits a read-only freeze, with the already accepted
    /// DELETE as its independent exit. It grants no reopen or discard.
    pub fn begin_resident_maintenance_for_delete(
        &self,
        expected: HeldAt,
        delete: FlatDelete,
        settlement: &RecoveryHolding,
        request: &'static MaintenanceRequest,
        mode: TurnMode,
    ) -> Result<(MaintenanceRequestId, MaintenanceId), Error> {
        self.with_holding_plan::<{ 4 + RECEIPT_TURNS }, RECEIPT_PINS, _>(
            expected,
            mode,
            |plan| {
                delete.plan(plan);
                settlement.plan(plan)?;
                request.plan(plan);
                Ok(())
            },
            |held, cell| {
                delete.check_accepted(held, self.id)?;
                let range = self.resident_maintenance_range(held, expected, false)?;
                self.locked(held)?.check_retirement_cursor(expected)?;
                let issue = self.check_recovery_role_locked(
                    held,
                    settlement,
                    RecoveryRole::SettlementMaintain,
                    range,
                )?;
                self.check_unmaintained(held, expected)?;
                let ticket = request.preflight(held)?;
                let current = MaintenanceControl::recovery(*settlement, issue).reference();
                let round =
                    cell.begin_maintenance(held, MaintenanceMode::ReadOnly, current.physical())?;
                self.bind_request(held, expected, ticket);
                ticket.start_independent(
                    held,
                    expected,
                    cell.id(),
                    round,
                    Control::Delete(current),
                );
                Ok((ticket, round))
            },
        )
    }
}
