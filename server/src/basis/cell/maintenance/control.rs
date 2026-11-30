//! Identity and liveness of the actual authority controlling a round.

use crate::{
    basis::{
        flat::{FlatId, FlatPermit, RecoveryHolding, RecoveryPermit, RecoveryRole},
        pend::{
            HoldingAccess, HoldingLocator,
            first_issue::{IssueId, Reference},
        },
    },
    metal::sync::treaty::{TurnAccess, TurnPlan},
};

use super::Error;

/// An actual held maintenance authorization. A Recoverable role is
/// bound to the original Flat's retained FirstIssue, not just its value.
#[derive(Clone, Copy)]
pub struct MaintenanceControl(Authority);

#[derive(Clone, Copy)]
enum Authority {
    Ordinary(HoldingAccess<FlatPermit>),
    Recovery(RecoveryHolding, IssueId),
}

/// The identity used for resident control and consent records. References
/// can be handed to a counterparty without giving it the actual holding.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct MaintenanceControlRef(Observation);

#[derive(Clone, Copy, Eq, PartialEq)]
enum Observation {
    Ordinary(HoldingLocator<FlatPermit>),
    Recovery(Reference<FlatId, RecoveryPermit>, IssueId),
}

impl From<HoldingAccess<FlatPermit>> for MaintenanceControl {
    fn from(holding: HoldingAccess<FlatPermit>) -> Self {
        Self(Authority::Ordinary(holding))
    }
}

impl From<HoldingLocator<FlatPermit>> for MaintenanceControlRef {
    fn from(reference: HoldingLocator<FlatPermit>) -> Self {
        Self(Observation::Ordinary(reference))
    }
}

impl PartialEq for MaintenanceControl {
    fn eq(&self, other: &Self) -> bool {
        self.reference() == other.reference()
    }
}

impl Eq for MaintenanceControl {}

impl MaintenanceControl {
    /// The Flat caller provides its actual retained founding issue, after
    /// validating its exact role and logical window under the joint Turn.
    pub(in crate::basis) fn recovery(holding: RecoveryHolding, issue: IssueId) -> Self {
        Self(Authority::Recovery(holding, issue))
    }

    pub(in crate::basis) fn ordinary_holding(self) -> Option<HoldingAccess<FlatPermit>> {
        match self.0 {
            Authority::Ordinary(holding) => Some(holding),
            Authority::Recovery(..) => None,
        }
    }

    pub(in crate::basis) fn recovery_holding(self) -> Option<(RecoveryHolding, IssueId)> {
        match self.0 {
            Authority::Ordinary(_) => None,
            Authority::Recovery(holding, issue) => Some((holding, issue)),
        }
    }

    pub fn reference(self) -> MaintenanceControlRef {
        match self.0 {
            Authority::Ordinary(holding) => holding.reference().into(),
            Authority::Recovery(holding, issue) => {
                MaintenanceControlRef::recovery(holding.reference(), issue)
            }
        }
    }

    pub fn plan(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.reference().plan(plan)
    }

    pub(super) fn validate(self, held: &mut TurnAccess<'_>, flat: FlatId) -> Result<(), Error> {
        match self.0 {
            Authority::Ordinary(holding) => {
                holding.resolve(held)?;
            }
            Authority::Recovery(holding, issue) => {
                let permit = holding.resolve(held, issue, flat)?;
                if !matches!(
                    permit.role(),
                    RecoveryRole::CurrentMaintain | RecoveryRole::SettlementMaintain
                ) {
                    return Err(Error::Scope);
                }
            }
        }
        Ok(())
    }

    pub(super) fn validate_initial(
        self,
        held: &mut TurnAccess<'_>,
        flat: FlatId,
    ) -> Result<(), Error> {
        self.validate_recovery_role(held, flat, RecoveryRole::CurrentMaintain)
    }

    pub(super) fn validate_settlement(
        self,
        held: &mut TurnAccess<'_>,
        flat: FlatId,
    ) -> Result<(), Error> {
        self.validate_recovery_role(held, flat, RecoveryRole::SettlementMaintain)
    }

    fn validate_recovery_role(
        self,
        held: &mut TurnAccess<'_>,
        flat: FlatId,
        role: RecoveryRole,
    ) -> Result<(), Error> {
        let Authority::Recovery(holding, issue) = self.0 else {
            return Err(Error::Scope);
        };
        if holding.resolve(held, issue, flat)?.role() != role {
            return Err(Error::Scope);
        }
        Ok(())
    }
}

impl MaintenanceControlRef {
    pub(super) fn same_authority(self, other: Self) -> bool {
        match (self.0, other.0) {
            (Observation::Ordinary(left), Observation::Ordinary(right)) => {
                left.pend_id() == right.pend_id()
            }
            _ => self == other,
        }
    }

    pub(in crate::basis) fn recovery(
        reference: Reference<FlatId, RecoveryPermit>,
        issue: IssueId,
    ) -> Self {
        Self(Observation::Recovery(reference, issue))
    }

    pub(super) fn ordinary(self) -> Result<HoldingLocator<FlatPermit>, Error> {
        match self.0 {
            Observation::Ordinary(reference) => Ok(reference),
            Observation::Recovery(..) => Err(Error::Scope),
        }
    }

    pub fn plan(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        match self.0 {
            Observation::Ordinary(reference) => reference.plan(plan)?,
            Observation::Recovery(reference, _) => reference.plan(plan)?,
        }
        Ok(())
    }

    pub(super) fn validate(self, held: &mut TurnAccess<'_>, flat: FlatId) -> Result<(), Error> {
        match self.0 {
            Observation::Ordinary(reference) => {
                reference.resolve(held)?;
            }
            Observation::Recovery(reference, issue) => reference.validate(held, issue, flat)?,
        }
        Ok(())
    }
}
