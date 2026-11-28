//! Read-only Resident maintenance under the original Recoverable issue.

use limen_treaty::model::PageRange;

use crate::{
    basis::cell::{
        MaintenanceControl, MaintenanceControlRef, MaintenanceId, MaintenanceMode,
        MaintenanceRequest, MaintenanceRequestId,
    },
    metal::sync::treaty::{TurnAccess, TurnMode},
};

use super::{
    Error, Flat, FlatDelete, HeldAt, Phase, RecoveryHolding, RecoveryReference, RecoveryRole,
    content::ContentDisposition,
};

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
        self.with_holding_plan::<5, _>(
            expected,
            mode,
            |plan| {
                current.plan(plan).expect("prepaid current role Turn");
                successor.plan(plan).expect("prepaid successor role Turn");
                request.plan(plan);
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
                    MaintenanceControl::recovery(*current, issue),
                    MaintenanceControlRef::recovery(successor, issue),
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
        self.with_holding_plan::<4, _>(
            expected,
            mode,
            |plan| {
                successor.plan(plan).expect("prepaid settlement role Turn");
                ticket.plan(plan);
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
                    MaintenanceControl::recovery(*successor, issue),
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
        let successor = ticket.control_successor()?;
        self.with_holding_plan::<5, _>(
            expected,
            mode,
            |plan| {
                current.plan(plan).expect("prepaid current role Turn");
                successor.plan(plan).expect("prepaid successor role Turn");
                ticket.plan(plan);
            },
            |held, cell| {
                let range = self.resident_maintenance_range(held, expected, true)?;
                let issue = self.check_recovery_role_locked(
                    held,
                    current,
                    RecoveryRole::CurrentMaintain,
                    range,
                )?;
                Ok(cell.begin_maintenance(
                    held,
                    expected,
                    ticket,
                    MaintenanceControl::recovery(*current, issue),
                )?)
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
        self.with_holding_plan::<4, _>(
            expected,
            mode,
            |plan| {
                successor.plan(plan).expect("prepaid settlement role Turn");
                ticket.plan(plan);
            },
            |held, cell| {
                let range = self.resident_maintenance_range(held, expected, false)?;
                let issue = self.check_recovery_role_locked(
                    held,
                    successor,
                    RecoveryRole::SettlementMaintain,
                    range,
                )?;
                Ok(cell.takeover_maintenance(
                    held,
                    expected,
                    round,
                    ticket,
                    MaintenanceControl::recovery(*successor, issue),
                )?)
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
        self.with_holding_plan::<5, _>(
            expected,
            mode,
            |plan| {
                delete.plan(plan);
                settlement.plan(plan).expect("prepaid settlement role Turn");
                request.plan(plan);
            },
            |held, cell| {
                delete.check_accepted(held, self.id)?;
                let range = self.resident_maintenance_range(held, expected, false)?;
                let state = self.locked(held)?;
                if state.phase != Phase::Shutting {
                    return Err(Error::Scope);
                }
                let slot = state
                    .tree
                    .lower_bound(|slot| {
                        let (_, holding) = state
                            .entries
                            .published_at(slot.index())
                            .expect("indexed Holding");
                        state.next_retirement.cmp(&holding.range.start())
                    })
                    .ok_or(Error::Gone)?;
                let (key, holding) = state
                    .entries
                    .published_at(slot.index())
                    .expect("indexed Holding");
                if state.held_at(key, holding) != expected {
                    return Err(Error::Scope);
                }
                let issue = self.check_recovery_role_locked(
                    held,
                    settlement,
                    RecoveryRole::SettlementMaintain,
                    range,
                )?;
                Ok(cell.begin_maintenance_for_delete(
                    held,
                    expected,
                    request,
                    MaintenanceControl::recovery(*settlement, issue),
                )?)
            },
        )
    }
}
