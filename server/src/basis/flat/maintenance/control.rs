//! Acting maintenance authority and projection of an original consent.

use crate::basis::{
    cell::ControlRef,
    pend::{
        HoldingAccess, HoldingLocator,
        first_issue::{IssueId, RECEIPT_PINS, RECEIPT_TURNS, Reference},
    },
};
use crate::metal::sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace};

use super::super::{
    Error, Flat, FlatId, FlatPermit, FlatRight, HeldAt, RecoveryHolding, RecoveryPermit,
    RecoveryRole,
};
use super::MaintenanceRequestId;

/// A typed observation retained by the original logical consent.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::basis::flat) enum ControlObservation {
    Ordinary(HoldingLocator<FlatPermit>),
    Recovery(Reference<FlatId, RecoveryPermit>, IssueId),
}

impl ControlObservation {
    pub(in crate::basis::flat) fn physical(self) -> ControlRef {
        match self {
            Self::Ordinary(holding) => ControlRef::Holding(holding.identity()),
            Self::Recovery(reference, issue) => {
                let (receive, original_issue) = reference.identity();
                debug_assert_eq!(issue, original_issue);
                ControlRef::Issued { receive, issue }
            }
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
pub struct MaintenanceControl(Authority);

#[derive(Clone, Copy)]
enum Authority {
    Ordinary(HoldingAccess<FlatPermit>),
    Recovery(RecoveryHolding, IssueId),
}

impl From<HoldingAccess<FlatPermit>> for MaintenanceControl {
    fn from(holding: HoldingAccess<FlatPermit>) -> Self {
        Self(Authority::Ordinary(holding))
    }
}

impl PartialEq for MaintenanceControl {
    fn eq(&self, other: &Self) -> bool {
        self.reference() == other.reference()
    }
}

impl Eq for MaintenanceControl {}

impl MaintenanceControl {
    pub(in crate::basis::flat) fn recovery(holding: RecoveryHolding, issue: IssueId) -> Self {
        Self(Authority::Recovery(holding, issue))
    }

    pub(in crate::basis::flat) fn ordinary_holding(self) -> Option<HoldingAccess<FlatPermit>> {
        match self.0 {
            Authority::Ordinary(holding) => Some(holding),
            Authority::Recovery(..) => None,
        }
    }

    pub(in crate::basis::flat) fn recovery_holding(self) -> Option<(RecoveryHolding, IssueId)> {
        match self.0 {
            Authority::Ordinary(_) => None,
            Authority::Recovery(holding, issue) => Some((holding, issue)),
        }
    }

    pub(in crate::basis::flat) fn reference(self) -> ControlObservation {
        match self.0 {
            Authority::Ordinary(holding) => ordinary(holding.reference()),
            Authority::Recovery(holding, issue) => recovery(holding.reference(), issue),
        }
    }

    pub fn plan(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        match self.0 {
            Authority::Ordinary(holding) => holding.plan(plan)?,
            Authority::Recovery(holding, _) => holding.plan(plan)?,
        }
        Ok(())
    }
}

pub(in crate::basis::flat) fn ordinary(
    reference: HoldingLocator<FlatPermit>,
) -> ControlObservation {
    ControlObservation::Ordinary(reference)
}

pub(in crate::basis::flat) fn recovery(
    reference: Reference<FlatId, RecoveryPermit>,
    issue: IssueId,
) -> ControlObservation {
    ControlObservation::Recovery(reference, issue)
}

pub(crate) fn maintenance_successor(
    ticket: MaintenanceRequestId,
) -> Result<HoldingLocator<FlatPermit>, Error> {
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
    ) -> Result<MaintenanceControl, Error> {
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
            Ok(MaintenanceControl::recovery(holder, issue))
        })?
    }

    pub(super) fn check_maintenance_access_locked(
        &self,
        held: &mut TurnAccess<'_>,
        expected: HeldAt,
        control: MaintenanceControl,
    ) -> Result<(), Error> {
        if let Some(ordinary) = control.ordinary_holding() {
            let state = self.locked(held)?;
            state.check_ordinary()?;
            state.check_open()?;
            return self.check_right(held, expected, ordinary.reference(), FlatRight::Maintain);
        }
        let (holding, issue) = control
            .recovery_holding()
            .expect("grouped maintenance role");
        self.check_recovery_maintenance_access_locked(held, expected, &holding, issue)
    }
}
