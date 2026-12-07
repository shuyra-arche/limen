//! Joint transitions of the original Slot's recoverable disposition.
mod admission;
mod candidate;
mod retirement;

use crate::basis::flat::data::RecoveryHolding;
use crate::basis::flat::{CareControl, Error, Flat, TurnAccess};

impl Flat {
    fn recovery_control(
        &self,
        held: &mut TurnAccess<'_>,
        holding: &RecoveryHolding,
    ) -> Result<CareControl, Error> {
        let issue = self.recovery_issue_locked(held)?;
        Ok(CareControl::recovery(*holding, issue))
    }
}
