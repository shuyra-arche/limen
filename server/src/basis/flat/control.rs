//! Acting maintenance authority and projection of an original consent.

use crate::basis::{
    cell::{self, ControlRef, MaintenanceRequestId},
    pend::{
        HoldingAccess, HoldingLocator,
        first_issue::{IssueId, Reference},
    },
};
use crate::metal::sync::treaty::TurnPlan;

use super::{FlatId, FlatPermit, RecoveryHolding, RecoveryPermit};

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
    pub(super) fn recovery(holding: RecoveryHolding, issue: IssueId) -> Self {
        Self(Authority::Recovery(holding, issue))
    }

    pub(super) fn ordinary_holding(self) -> Option<HoldingAccess<FlatPermit>> {
        match self.0 {
            Authority::Ordinary(holding) => Some(holding),
            Authority::Recovery(..) => None,
        }
    }

    pub(super) fn recovery_holding(self) -> Option<(RecoveryHolding, IssueId)> {
        match self.0 {
            Authority::Ordinary(_) => None,
            Authority::Recovery(holding, issue) => Some((holding, issue)),
        }
    }

    pub(super) fn reference(self) -> ControlRef {
        match self.0 {
            Authority::Ordinary(holding) => ordinary(holding.reference()),
            Authority::Recovery(holding, issue) => recovery(holding.reference(), issue),
        }
    }

    pub fn plan(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), cell::Error> {
        match self.0 {
            Authority::Ordinary(holding) => holding.plan(plan)?,
            Authority::Recovery(holding, _) => holding.plan(plan)?,
        }
        Ok(())
    }
}

pub(super) fn ordinary(reference: HoldingLocator<FlatPermit>) -> ControlRef {
    ControlRef::Ordinary(reference.erase())
}

pub(super) fn recovery(reference: Reference<FlatId, RecoveryPermit>, issue: IssueId) -> ControlRef {
    ControlRef::Recovery(reference.erase(), issue)
}

pub(crate) fn maintenance_successor(
    ticket: MaintenanceRequestId,
) -> Result<HoldingLocator<FlatPermit>, cell::Error> {
    match ticket.control_successor()? {
        ControlRef::Ordinary(reference) => reference.typed().ok_or(cell::Error::Scope),
        ControlRef::Recovery(..) => Err(cell::Error::Scope),
    }
}
