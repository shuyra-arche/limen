//! Read-only Resident maintenance under the original Recoverable issue.

use limen_treaty::model::PageRange;

use crate::{
    basis::{
        cage::consent::{RECEIPT_PINS, RECEIPT_TURNS},
        cell::{CareId, CareMode, CellLocator},
        pend::HoldingIdentity,
    },
    utils::sync::treaty::{TurnAccess, TurnMode, TurnPlan},
};

use super::super::{
    Error, Flat, FlatDelete, HeldAt, RecoveryHolding, RecoveryReference, RecoveryRole, Residence,
};
use super::{Admission, CareControl, CareRequest, CareRequestId, Succession, Successor};

impl Flat {
    fn resident_maintenance_range(
        &self,
        held: &mut TurnAccess<'_>,
        expected: HeldAt,
        admission: Admission,
    ) -> Result<PageRange, Error> {
        let state = self.locked(held)?;
        if matches!(admission, Admission::Open) {
            state.check_open()?;
        }
        let slot = state.original(expected)?;
        if !matches!(slot.residence(), Some(Residence::Resident(_))) {
            return Err(Error::Scope);
        }
        Ok(slot.range)
    }

    fn with_resident_controllers<T>(
        &self,
        expected: HeldAt,
        current: &RecoveryHolding,
        successor: RecoveryReference,
        mode: TurnMode,
        request: impl FnOnce(&mut TurnPlan<'_, '_>),
        apply: impl FnOnce(&mut TurnAccess<'_>, CellLocator, HoldingIdentity) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.with_slot_plan::<{ 3 + 2 * RECEIPT_TURNS }, { 2 * RECEIPT_PINS }, _>(
            expected,
            mode,
            |plan| {
                current.plan(plan)?;
                successor.plan(plan)?;
                request(plan);
                Ok(())
            },
            |held, cell| {
                let range = self.resident_maintenance_range(held, expected, Admission::Open)?;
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
                let current = current.holding_identity(held, issue, self.id)?;
                apply(held, cell, current)
            },
        )
    }

    /// Offer a read-only round for the exact resident contents. Observing
    /// the settlement root does not supply its separate consent.
    pub fn prepare_resident_maintenance(
        &self,
        expected: HeldAt,
        current: &RecoveryHolding,
        successor: RecoveryReference,
        request: &'static CareRequest,
        mode: TurnMode,
    ) -> Result<CareRequestId, Error> {
        self.with_resident_controllers(
            expected,
            current,
            successor,
            mode,
            |plan| request.plan(plan),
            |held, _, current| {
                request.offer(
                    held,
                    expected,
                    CareMode::ReadOnly,
                    current,
                    Successor::Recovery(successor),
                )
            },
        )
    }

    pub fn accept_resident_maintenance(
        &self,
        expected: HeldAt,
        ticket: CareRequestId,
        successor: &RecoveryHolding,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.resident_succession(expected, ticket, successor, Succession::Accept, mode)
    }

    pub fn begin_resident_maintenance(
        &self,
        expected: HeldAt,
        ticket: CareRequestId,
        current: &RecoveryHolding,
        mode: TurnMode,
    ) -> Result<CareId, Error> {
        let original = ticket.control_successor()?;
        let Successor::Recovery(successor) = original else {
            return Err(Error::Scope);
        };
        self.with_resident_controllers(
            expected,
            current,
            successor,
            mode,
            |plan| ticket.plan(plan),
            |held, cell, current| {
                self.begin_consented(held, expected, cell, ticket, current, original)
            },
        )
    }

    /// An original consented round remains recoverable when the old
    /// controller exits or DELETE closes ordinary admission.
    pub fn takeover_resident_maintenance(
        &self,
        expected: HeldAt,
        round: CareId,
        ticket: CareRequestId,
        successor: &RecoveryHolding,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.resident_succession(
            expected,
            ticket,
            successor,
            Succession::Takeover(round),
            mode,
        )
    }

    fn resident_succession(
        &self,
        expected: HeldAt,
        ticket: CareRequestId,
        successor: &RecoveryHolding,
        action: Succession,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.with_slot_plan::<{ 3 + RECEIPT_TURNS }, RECEIPT_PINS, _>(
            expected,
            mode,
            |plan| {
                successor.plan(plan)?;
                ticket.plan(plan);
                Ok(())
            },
            |held, cell| {
                let range = self.resident_maintenance_range(held, expected, action.admission())?;
                let issue = self.check_recovery_role_locked(
                    held,
                    successor,
                    RecoveryRole::SettlementMaintain,
                    range,
                )?;
                let successor = CareControl::recovery(held, self.id, *successor, issue)?;
                self.succeed_held(held, expected, cell, action, ticket, successor)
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
        request: &'static CareRequest,
        mode: TurnMode,
    ) -> Result<(CareRequestId, CareId), Error> {
        self.with_slot_plan::<{ 4 + RECEIPT_TURNS }, RECEIPT_PINS, _>(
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
                let range = self.resident_maintenance_range(held, expected, Admission::Existing)?;
                self.locked(held)?.check_retirement_cursor(expected)?;
                let issue = self.check_recovery_role_locked(
                    held,
                    settlement,
                    RecoveryRole::SettlementMaintain,
                    range,
                )?;
                self.check_unmaintained(held, expected)?;
                let ticket = request.preflight(held)?;
                let current = settlement.holding_identity(held, issue, self.id)?;
                let round = cell.begin_maintenance(held, CareMode::ReadOnly, current)?;
                self.bind_request(held, expected, ticket);
                ticket.start_independent(held, round);
                Ok((ticket, round))
            },
        )
    }
}
