//! Joint transitions of the original Slot's recoverable disposition.
mod admission;
mod candidate;
mod retirement;

pub(in crate::basis::hold) use retirement::SettledContent;

use super::{Boundary, CareResult, DecisionId, Evidence, RecoveryHolding, decision::ContentCommit};
use crate::basis::hold::{CareControl, Error, Flat, TurnAccess};
use crate::basis::material::CellLocator;

impl Flat {
    /// Resolve the actual evidence and the original content record under
    /// the same physical boundary for both Open and Release.
    fn plan_content_exit<'held>(
        &self,
        held: &mut TurnAccess<'held>,
        cell: CellLocator,
        boundary: Boundary,
        decision: DecisionId,
        evidence: &Evidence,
        release: Option<&retirement::Release>,
    ) -> Result<ContentCommit<'held>, Error> {
        let phase = cell.maintenance_phase(held, boundary.maintenance)?;
        let state = self.locked(held)?;
        let binding = state.content_index()?.evidence(decision, state.phase())?;
        let authorize = binding.resolve(held, evidence, boundary, phase)?;
        let state = self.locked(held)?;
        let (index, data) = state.decisions_and_data(boundary.held)?;
        let exit = match release {
            None => CareResult::Opened,
            Some(retirement::Release::Delete(_)) if data.publication.is_none() => {
                return Err(Error::Scope);
            }
            Some(_) => CareResult::Released,
        };
        Ok(authorize(index, data, state.phase(), exit)?)
    }

    fn recovery_control(
        &self,
        held: &mut TurnAccess<'_>,
        holding: &RecoveryHolding,
    ) -> Result<CareControl, Error> {
        let issue = self.recovery_issue_locked(held)?;
        CareControl::recovery(held, self.id, *holding, issue)
    }
}
