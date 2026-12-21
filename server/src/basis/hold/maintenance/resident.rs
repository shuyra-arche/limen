//! Read-only Resident maintenance under the original Recoverable issue.

use limen_treaty::model::PageRange;

use crate::{
    basis::{
        cage::consent::{RECEIPT_PINS, RECEIPT_TURNS},
        care::{CareId, CareMode},
        material::CellLocator,
        pend::HoldingIdentity,
    },
    utils::sync::treaty::{TurnAccess, TurnMode, TurnPlan},
};

use super::super::{
    Error, Flat, FlatDelete, HeldAt, RecoveryHolding, RecoveryReference, RecoveryRole,
};
use super::{CareControl, CareRequest, CareRequestId, Successor};

impl Flat {
    fn resident_maintenance_range(
        &self,
        held: &mut TurnAccess<'_>,
        expected: HeldAt,
    ) -> Result<PageRange, Error> {
        let state = self.locked(held)?;
        let slot = state.original(expected)?;
        if slot.publication(expected.flat()).is_none() {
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
                self.locked(held)?.check_open()?;
                let range = self.resident_maintenance_range(held, expected)?;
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

    fn resident_succession(
        &self,
        expected: HeldAt,
        ticket: CareRequestId,
        successor: &RecoveryHolding,
        round: Option<CareId>,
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
                if round.is_none() {
                    self.locked(held)?.check_open()?;
                }
                let range = self.resident_maintenance_range(held, expected)?;
                let issue = self.check_recovery_role_locked(
                    held,
                    successor,
                    RecoveryRole::SettlementMaintain,
                    range,
                )?;
                let successor = CareControl::recovery(held, self.id, *successor, issue)?;
                ticket.succeed_held(held, self, expected, cell, round, successor)
            },
        )
    }
}

impl CareRequest {
    /// Offer a read-only round for the exact resident contents. Observing
    /// the settlement root does not supply its separate consent.
    pub fn prepare_resident(
        &'static self,
        flat: &Flat,
        expected: HeldAt,
        current: &RecoveryHolding,
        successor: RecoveryReference,
        mode: TurnMode,
    ) -> Result<CareRequestId, Error> {
        flat.with_resident_controllers(
            expected,
            current,
            successor,
            mode,
            |plan| self.plan(plan),
            |held, _, current| {
                self.offer(
                    held,
                    expected,
                    CareMode::ReadOnly,
                    current,
                    Successor::Recovery(successor),
                )
            },
        )
    }

    /// Start the original close's preservation round on its current
    /// Resident. This commits a read-only freeze, with the already accepted
    /// DELETE as its independent exit. It grants no reopen or discard.
    pub fn begin_for_delete(
        &'static self,
        flat: &Flat,
        expected: HeldAt,
        delete: FlatDelete,
        settlement: &RecoveryHolding,
        mode: TurnMode,
    ) -> Result<(CareRequestId, CareId), Error> {
        flat.with_slot_plan::<{ 4 + RECEIPT_TURNS }, RECEIPT_PINS, _>(
            expected,
            mode,
            |plan| {
                delete.plan(plan);
                settlement.plan(plan)?;
                self.plan(plan);
                Ok(())
            },
            |held, cell| {
                delete.head(held, flat, expected)?;
                let range = flat.resident_maintenance_range(held, expected)?;
                let issue = flat.check_recovery_role_locked(
                    held,
                    settlement,
                    RecoveryRole::SettlementMaintain,
                    range,
                )?;
                flat.check_unmaintained(held, expected)?;
                let ticket = self.preflight(held)?;
                let current = settlement.holding_identity(held, issue, flat.id)?;
                let round = cell.begin_maintenance(held, CareMode::ReadOnly, current)?;
                flat.bind_request(held, expected, ticket);
                ticket.start_independent(held, round);
                Ok((ticket, round))
            },
        )
    }
}

impl CareRequestId {
    pub fn accept_resident(
        self,
        flat: &Flat,
        expected: HeldAt,
        successor: &RecoveryHolding,
        mode: TurnMode,
    ) -> Result<(), Error> {
        flat.resident_succession(expected, self, successor, None, mode)
    }

    pub fn begin_resident(
        self,
        flat: &Flat,
        expected: HeldAt,
        current: &RecoveryHolding,
        mode: TurnMode,
    ) -> Result<CareId, Error> {
        let original = self.control_successor()?;
        let Successor::Recovery(successor) = original else {
            return Err(Error::Scope);
        };
        flat.with_resident_controllers(
            expected,
            current,
            successor,
            mode,
            |plan| self.plan(plan),
            |held, cell, current| {
                self.begin_consented(held, flat, expected, cell, current, original)
            },
        )
    }

    /// An original consented round remains recoverable when the old
    /// controller exits or DELETE closes ordinary admission.
    pub fn takeover_resident(
        self,
        flat: &Flat,
        expected: HeldAt,
        round: CareId,
        successor: &RecoveryHolding,
        mode: TurnMode,
    ) -> Result<(), Error> {
        flat.resident_succession(expected, self, successor, Some(round), mode)
    }
}
