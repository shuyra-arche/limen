//! Acting maintenance authority and projection of an original consent.

use crate::basis::{
    cell::{self, ControlRef},
    pend::{
        HoldingAccess, HoldingLocator,
        first_issue::{IssueId, Reference},
    },
};
use crate::metal::sync::treaty::TurnPlan;

use super::{FlatId, FlatPermit, MaintenanceRequestId, RecoveryHolding, RecoveryPermit};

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

    pub fn plan(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), cell::Error> {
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
) -> Result<HoldingLocator<FlatPermit>, cell::Error> {
    match ticket.control_successor()? {
        ControlObservation::Ordinary(reference) => Ok(reference),
        ControlObservation::Recovery(..) => Err(cell::Error::Scope),
    }
}
