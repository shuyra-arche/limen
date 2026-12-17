//! Real closed Candidate publication and exact Recoverable disposition exits.

use crate::basis::flat::FlatTurn;

use crate::basis::flat::data::{
    Boundary, DecisionId, Evidence, RecoveryHolding, RecoveryRole, Residence,
    decision::{ContentCancellation, ContentCommit},
};
use crate::basis::flat::{
    CareControl, CareRequestId, CareResult, Error, Flat, FlatDelete, FlatRetirement, HeldAt, Phase,
    State, TurnAccess, TurnMode, care::Settlement,
};
use crate::basis::{
    cage::consent::{RECEIPT_PINS, RECEIPT_TURNS},
    cell::{CellId, CellLocator, CellReturn},
};

/// The exact content obligation discharged in this Turn. Neither absence
/// of a pending decision nor a maintenance receipt is sufficient by itself.
pub(in crate::basis::flat) struct SettledContent<'turn> {
    boundary: Boundary,
    _turn: FlatTurn<'turn>,
}

impl SettledContent<'_> {
    pub(in crate::basis::flat) fn boundary(&self) -> Boundary {
        self.boundary
    }
}

pub(super) enum Release {
    Controlled(CareControl),
    Delete(FlatDelete),
}

impl State {
    fn finish_content_release<'turn>(
        &mut self,
        turn: FlatTurn<'turn>,
        commit: ContentCommit<'turn>,
    ) -> SettledContent<'turn> {
        let boundary = commit.release_boundary();
        let (index, data) = self
            .decisions_and_data_mut(boundary.held)
            .expect("preflighted content release");
        data.publish_commit(index, turn, boundary.held, commit);
        SettledContent {
            boundary,
            _turn: turn,
        }
    }

    pub(in crate::basis::flat) fn finish_candidate_withdrawal<'turn>(
        &mut self,
        turn: FlatTurn<'turn>,
        boundary: Boundary,
        cancellation: Option<ContentCancellation<'turn>>,
    ) -> SettledContent<'turn> {
        let (index, data) = self
            .decisions_and_data_mut(boundary.held)
            .expect("preflighted Candidate withdrawal");
        assert_eq!(data.disposition(), Residence::Candidate);
        if let Some(cancellation) = cancellation {
            data.publish_cancel(index, turn, boundary.held, cancellation);
        }
        SettledContent {
            boundary,
            _turn: turn,
        }
    }
}

impl Flat {
    /// Settle a Resident only with its exact accepted Preserve/Discard
    /// evidence and independently live RELEASE. Advertise the original
    /// Cell to its actual prepaid retirement owner in the same commit.
    pub fn release_content(
        &self,
        boundary: Boundary,
        ticket: CareRequestId,
        current: &RecoveryHolding,
        release: &RecoveryHolding,
        decision: DecisionId,
        evidence: &Evidence,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let (_, returning) = self.recovery_exit(boundary.held)?;
        self.with_slot_plan::<{ 4 + 3 * RECEIPT_TURNS }, { 3 * RECEIPT_PINS }, _>(
            boundary.held,
            mode,
            |plan| {
                ticket.plan(plan);
                current.plan(plan)?;
                release.plan(plan)?;
                evidence.plan(plan)?;
                returning.plan(plan);
                Ok(())
            },
            |held, cell| {
                let control = self.recovery_control(held, current)?;
                let issue = self.recovery_issue_locked(held)?;
                let permit = release.resolve(held, issue, self.id)?;
                let state = self.locked(held)?;
                let extent = state.original(boundary.held)?.range;
                let role = permit.role();
                if !matches!(
                    role,
                    RecoveryRole::CurrentRelease | RecoveryRole::SettlementRelease
                ) || (state.phase() == Phase::Retiring
                    && role != RecoveryRole::SettlementRelease)
                {
                    return Err(Error::Scope);
                }
                self.check_recovery_role_locked(held, release, role, extent)?;
                self.release_resident(
                    held,
                    cell,
                    boundary,
                    ticket,
                    decision,
                    evidence,
                    returning,
                    Release::Controlled(control),
                )
            },
        )
    }

    /// Finish the original accepted DELETE's current Resident after its
    /// exact authorized Preserve/Discard and synchronization. The original
    /// decision and return still have to be live; only new RELEASE admission
    /// is unnecessary on this already accepted close path.
    pub fn release_content_for_delete(
        &self,
        boundary: Boundary,
        ticket: CareRequestId,
        delete: FlatDelete,
        decision: DecisionId,
        evidence: &Evidence,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let (owner, returning) = self.recovery_exit(boundary.held)?;
        self.with_slot_plan::<{ 5 + RECEIPT_TURNS }, RECEIPT_PINS, _>(
            boundary.held,
            mode,
            |plan| {
                delete.plan(plan);
                ticket.plan(plan);
                evidence.plan(plan)?;
                returning.plan(plan);
                Ok(())
            },
            |held, cell| {
                delete.check_accepted(held, self.id)?;
                delete.check_recovery_withdrawal(held, self.id, owner)?;
                self.release_resident(
                    held,
                    cell,
                    boundary,
                    ticket,
                    decision,
                    evidence,
                    returning,
                    Release::Delete(delete),
                )
            },
        )
    }

    /// The admission routes differ, but both must discharge the very same
    /// decision, maintenance and prepaid Cell return. Only DELETE owns a cursor.
    fn release_resident(
        &self,
        held: &mut TurnAccess<'_>,
        cell: CellLocator,
        boundary: Boundary,
        ticket: CareRequestId,
        decision: DecisionId,
        evidence: &Evidence,
        returning: &'static CellReturn,
        release: Release,
    ) -> Result<(), Error> {
        let at = boundary.held;
        let cursor = match release {
            Release::Controlled(_) => None,
            Release::Delete(_) => Some(self.locked(held)?.check_retirement_cursor(at)?),
        };
        self.check_recovery_exit(held, at, cell.id(), returning)?;
        let commit =
            self.plan_content_exit(held, cell, boundary, decision, evidence, Some(&release))?;
        let exit = match release {
            Release::Controlled(control) => self.check_controlled_exit(
                held,
                at,
                cell,
                boundary.maintenance,
                boundary.after,
                ticket,
                control,
                CareResult::Released,
            )?,
            Release::Delete(delete) => self.check_settlement(
                held,
                at,
                cell,
                boundary.maintenance,
                boundary.after,
                ticket,
                Settlement::Delete(delete),
            )?,
        };
        Self::commit_cell_exit(held, cell, &exit)?;
        let turn = FlatTurn::new(held);
        let settled = self
            .locked(held)
            .expect("preflighted original Flat")
            .finish_content_release(turn, commit);
        let disposition = self.consume_maintained(held, exit, Some(settled));
        returning.receive_disposition(held, disposition);
        if let Some(cursor) = cursor {
            cursor.advance(self.locked(held).expect("protected Flat"));
        }
        Ok(())
    }

    /// The resident independent withdrawal preaccepted by construction.
    /// It can settle a closed Candidate's original bytes after caller or
    /// permission loss. It never consumes a Resident's contents.
    pub fn withdraw_candidate(
        &self,
        boundary: Boundary,
        ticket: CareRequestId,
        delete: FlatDelete,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let (owner, returning) = self.recovery_exit(boundary.held)?;
        self.with_slot_plan::<5, 0, _>(
            boundary.held,
            mode,
            |plan| {
                delete.plan(plan);
                ticket.plan(plan);
                returning.plan(plan);
                Ok(())
            },
            |held, cell| {
                delete.check_recovery_withdrawal(held, self.id, owner)?;
                self.check_recovery_exit(held, boundary.held, cell.id(), returning)?;
                let turn = FlatTurn::new(held);
                let state = self.locked(held)?;
                let (index, data) = state.decisions_and_data(boundary.held)?;
                if data.disposition() != Residence::Candidate {
                    return Err(Error::Scope);
                }
                let cancellation = data.plan_cancel(index, turn, boundary.held, boundary)?;
                let exit = self.check_settlement(
                    held,
                    boundary.held,
                    cell,
                    boundary.maintenance,
                    boundary.after,
                    ticket,
                    Settlement::CandidateWithdrawal(delete),
                )?;
                Self::commit_cell_exit(held, cell, &exit)?;
                let turn = FlatTurn::new(held);
                let state = self.locked(held).expect("preflighted original Flat");
                let settled = state.finish_candidate_withdrawal(turn, boundary, cancellation);
                let disposition = self.consume_maintained(held, exit, Some(settled));
                returning.receive_disposition(held, disposition);
                Ok(())
            },
        )
    }

    // Discovery chooses the actual linear disposition's receiver. The
    // final Turn revalidates it before any content or maintenance commit.
    fn recovery_exit(
        &self,
        at: HeldAt,
    ) -> Result<(&'static FlatRetirement, &'static CellReturn), Error> {
        self.slot.state.acquire(|state| {
            state.check_instance(self.id)?;
            let owner = state.recovery_return()?;
            let prepaid = state.original(at)?.cell.prepaid_return();
            Ok((owner, prepaid.unwrap_or(owner.recovery_returns())))
        })?
    }

    fn check_recovery_exit(
        &self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        id: CellId,
        returning: &'static CellReturn,
    ) -> Result<(), Error> {
        let state = self.locked(held)?;
        let original = state.original(at)?;
        if original.cell.id() != id {
            return Err(Error::Scope);
        }
        let expected = original.cell.prepaid_return();
        let receiver = expected.unwrap_or(state.recovery_return()?.recovery_returns());
        if !core::ptr::eq(receiver, returning) {
            return Err(Error::Scope);
        }
        Ok(returning.check_disposition(held, id, expected)?)
    }
}
