//! Acting maintenance authority and projection of an original consent.

use crate::basis::{
    cage::consent::{IssueId, RECEIPT_PINS, RECEIPT_TURNS},
    pend::{HoldingAccess, HoldingIdentity, Observe},
};
use crate::utils::sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace};

use super::super::{
    Error, Flat, FlatId, FlatPermit, FlatRight, HeldAt, RecoveryHolding, RecoveryReference,
    RecoveryRole,
};
use super::{Admission, CareRequestId};

/// Acting grants and their observations have the same shape. Only the
/// held form can enter a new operation or authorize a controlled exit.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::basis::flat) enum Authority<Ordinary, Grouped> {
    Ordinary(Ordinary),
    Recovery(Grouped, IssueId, HoldingIdentity),
}

pub(in crate::basis::flat) type ControlObservation =
    Authority<HoldingAccess<FlatPermit, Observe>, RecoveryReference>;

impl ControlObservation {
    pub(in crate::basis::flat) fn physical(self) -> HoldingIdentity {
        match self {
            Self::Ordinary(holding) => holding.identity(),
            Self::Recovery(_, _, identity) => identity,
        }
    }

    pub(super) fn same_authority(self, other: Self) -> bool {
        match (self, other) {
            (Self::Ordinary(left), Self::Ordinary(right)) => left.pend_id() == right.pend_id(),
            _ => self == other,
        }
    }
}

/// An actual held ordinary grant or a grouped holding in its original issue.
#[derive(Clone, Copy)]
pub struct CareControl(Authority<HoldingAccess<FlatPermit>, RecoveryHolding>);

impl From<HoldingAccess<FlatPermit>> for CareControl {
    fn from(holding: HoldingAccess<FlatPermit>) -> Self {
        Self(Authority::Ordinary(holding))
    }
}

impl PartialEq for CareControl {
    fn eq(&self, other: &Self) -> bool {
        self.reference() == other.reference()
    }
}

impl Eq for CareControl {}

impl CareControl {
    pub(in crate::basis::flat) fn recovery(
        held: &mut TurnAccess<'_>,
        flat: FlatId,
        holding: RecoveryHolding,
        issue: IssueId,
    ) -> Result<Self, Error> {
        let identity = holding.holding_identity(held, issue, flat)?;
        Ok(Self(Authority::Recovery(holding, issue, identity)))
    }

    pub(in crate::basis::flat) fn reference(self) -> ControlObservation {
        match self.0 {
            Authority::Ordinary(holding) => ordinary(holding.reference()),
            Authority::Recovery(holding, issue, identity) => {
                ControlObservation::Recovery(holding.reference(), issue, identity)
            }
        }
    }

    pub fn plan(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        match self.0 {
            Authority::Ordinary(holding) => holding.plan(plan)?,
            Authority::Recovery(holding, ..) => holding.plan(plan)?,
        }
        Ok(())
    }
}

pub(in crate::basis::flat) fn ordinary(
    reference: HoldingAccess<FlatPermit, Observe>,
) -> ControlObservation {
    ControlObservation::Ordinary(reference)
}

pub(super) fn recovery(
    held: &mut TurnAccess<'_>,
    flat: FlatId,
    reference: RecoveryReference,
    issue: IssueId,
) -> Result<ControlObservation, Error> {
    let identity = reference.holding_identity(held, issue, flat)?;
    Ok(ControlObservation::Recovery(reference, issue, identity))
}

pub(crate) fn maintenance_successor(
    ticket: CareRequestId,
) -> Result<HoldingAccess<FlatPermit, Observe>, Error> {
    match ticket.control_successor()? {
        ControlObservation::Ordinary(reference) => Ok(reference),
        ControlObservation::Recovery(..) => Err(Error::Scope),
    }
}

impl Flat {
    /// Bind an actual grouped holder to this Flat's retained founding issue.
    /// Preparing or accepting bytes still checks the exact round and window
    /// under the joint Turn. An observer cannot obtain this actuator.
    pub fn recovery_maintenance_control(
        &self,
        holder: RecoveryHolding,
        mode: TurnMode,
    ) -> Result<CareControl, Error> {
        let mut workspace = TurnWorkspace::<{ 1 + RECEIPT_TURNS }>::new();
        let mut pins = [const { None }; RECEIPT_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        plan.insert(&self.slot.state).expect("original Flat");
        holder.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            let issue = self.recovery_issue_locked(held)?;
            let permit = holder.resolve(held, issue, self.id)?;
            if !matches!(
                permit.role(),
                RecoveryRole::CurrentMaintain | RecoveryRole::SettlementMaintain
            ) {
                return Err(Error::Scope);
            }
            CareControl::recovery(held, self.id, holder, issue)
        })?
    }

    pub(super) fn check_maintenance_access_locked(
        &self,
        held: &mut TurnAccess<'_>,
        expected: HeldAt,
        control: CareControl,
    ) -> Result<(), Error> {
        if matches!(control.0, Authority::Ordinary(_)) {
            self.locked(held)?.admit_ordinary(Admission::Open)?;
        }
        self.check_maintenance_control(held, expected, control)
    }

    // Exit callers already checked the disposition-specific admission
    // (release, conversion or reopen). Recheck the acting root in all cases.
    pub(super) fn check_maintenance_control(
        &self,
        held: &mut TurnAccess<'_>,
        expected: HeldAt,
        control: CareControl,
    ) -> Result<(), Error> {
        match control.0 {
            Authority::Ordinary(holding) => {
                self.check_right(held, expected, holding.reference(), FlatRight::Maintain)
            }
            Authority::Recovery(holding, issue, _) => {
                self.check_recovery_maintenance_access_locked(held, expected, &holding, issue)
            }
        }
    }
}
