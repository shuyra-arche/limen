//! Joint transitions of the original Slot's recoverable disposition.
mod admission;
mod candidate;
mod retirement;

pub(in crate::basis::flat) use retirement::SettledContent;

use super::{
    Boundary, ContentExit, DecisionId, Evidence, RecoveryHolding, decision::ContentCommit,
};
use crate::basis::cell::CellLocator;
use crate::basis::flat::{CareControl, Error, Flat, TurnAccess};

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
        let evidence = binding.resolve(held, evidence)?;
        let state = self.locked(held)?;
        let (index, data) = state.decisions_and_data(boundary.held)?;
        let exit = match release {
            None => ContentExit::Open,
            Some(retirement::Release::Delete(_))
                if !matches!(
                    data.disposition(index.scope()),
                    super::Residence::Resident(_)
                ) =>
            {
                return Err(Error::Scope);
            }
            Some(_) => ContentExit::Release,
        };
        Ok(data.plan_commit(
            index,
            boundary.held,
            state.phase(),
            phase,
            boundary,
            decision,
            exit,
            evidence,
        )?)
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
