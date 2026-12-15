//! Real closed Candidate publication and exact Recoverable disposition exits.

use crate::basis::flat::FlatTurn;

use crate::basis::flat::data::{
    Boundary, ContentExit, DecisionId, Evidence, RecoveryHolding, RecoveryRole, Residence,
    decision::{ContentCancellation, ContentCommit},
};
use crate::basis::flat::{
    CareRequestId, CareResult, Error, Flat, FlatDelete, FlatRetirement, HeldAt, Phase, State,
    TurnAccess, TurnMode, care::Settlement,
};
use crate::basis::{
    cage::consent::{RECEIPT_PINS, RECEIPT_TURNS},
    cell::{CellId, CellReturn},
};

impl State {
    fn finish_content_release<'turn>(
        &mut self,
        turn: FlatTurn<'turn>,
        at: HeldAt,
        commit: ContentCommit<'turn>,
    ) {
        assert!(commit.releases(), "original content release");
        let (index, holding) = self
            .content_and_holding_mut(at)
            .expect("preflighted content release");
        holding.publish_commit(index, turn, at, commit);
        self.detach_content(at);
    }

    pub(in crate::basis::flat) fn finish_candidate_withdrawal<'turn>(
        &mut self,
        turn: FlatTurn<'turn>,
        at: HeldAt,
        cancellation: Option<ContentCancellation<'turn>>,
    ) {
        let (index, holding) = self
            .content_and_holding_mut(at)
            .expect("preflighted Candidate withdrawal");
        assert_eq!(holding.disposition(), Residence::Candidate);
        if let Some(cancellation) = cancellation {
            holding.publish_cancel(index, turn, at, cancellation);
        }
        self.detach_content(at);
    }

    // The original content obligation is settled before the address index
    // can return the sole Cell. All steps remain in the same Flat Turn.
    fn detach_content(&mut self, at: HeldAt) {
        self.original_mut(at).expect("original Slot").detach_data();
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
        self.with_holding_plan::<{ 4 + 3 * RECEIPT_TURNS }, { 3 * RECEIPT_PINS }, _>(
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
                self.check_recovery_exit(held, boundary.held, cell.id(), returning)?;
                let phase = cell.maintenance_phase(held, boundary.maintenance)?;
                let state = self.locked(held)?;
                let binding = state.content_index()?.evidence(decision, state.phase())?;
                let evidence = binding.resolve(held, evidence)?;
                let state = self.locked(held)?;
                let (content, holding) = state.content_and_holding(boundary.held)?;
                let commit = holding.plan_commit(
                    content,
                    boundary.held,
                    state.phase(),
                    phase,
                    boundary,
                    decision,
                    ContentExit::Release,
                    evidence,
                )?;
                let exit = self.check_controlled_exit(
                    held,
                    boundary.held,
                    cell,
                    boundary.maintenance,
                    boundary.after,
                    ticket,
                    control,
                    CareResult::Released,
                )?;
                Self::commit_cell_exit(held, cell, &exit)?;
                let turn = FlatTurn::new(held);
                let state = self.locked(held).expect("preflighted original Flat");
                state.finish_content_release(turn, boundary.held, commit);
                self.finish_request(held, exit);
                let state = self.locked(held).expect("original Flat remains protected");
                let disposition = state.remove(boundary.held);
                returning.receive_disposition(held, disposition);
                Ok(())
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
        self.with_holding_plan::<{ 5 + RECEIPT_TURNS }, RECEIPT_PINS, _>(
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
                let extent = self.locked(held)?.check_retirement_cursor(boundary.held)?;
                self.check_recovery_exit(held, boundary.held, cell.id(), returning)?;
                let phase = cell.maintenance_phase(held, boundary.maintenance)?;
                let state = self.locked(held)?;
                let binding = state.content_index()?.evidence(decision, state.phase())?;
                let evidence = binding.resolve(held, evidence)?;
                let state = self.locked(held)?;
                let (content, holding) = state.content_and_holding(boundary.held)?;
                if !matches!(holding.disposition(), Residence::Resident(_)) {
                    return Err(Error::Scope);
                }
                let commit = holding.plan_commit(
                    content,
                    boundary.held,
                    state.phase(),
                    phase,
                    boundary,
                    decision,
                    ContentExit::Release,
                    evidence,
                )?;
                let exit = self.check_settlement(
                    held,
                    boundary.held,
                    cell,
                    boundary.maintenance,
                    boundary.after,
                    ticket,
                    Settlement::Delete(delete),
                )?;
                Self::commit_cell_exit(held, cell, &exit)?;
                let turn = FlatTurn::new(held);
                let state = self.locked(held).expect("preflighted original Flat");
                state.finish_content_release(turn, boundary.held, commit);
                self.finish_request(held, exit);
                let state = self.locked(held).expect("original Flat remains protected");
                let disposition = state.settle_retirement_holding(boundary.held, extent);
                returning.receive_disposition(held, disposition);
                Ok(())
            },
        )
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
        self.with_holding_plan::<5, 0, _>(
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
                let (content, holding) = state.content_and_holding(boundary.held)?;
                if holding.disposition() != Residence::Candidate {
                    return Err(Error::Scope);
                }
                let cancellation = holding.plan_cancel(content, turn, boundary.held, boundary)?;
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
                state.finish_candidate_withdrawal(turn, boundary.held, cancellation);
                self.finish_request(held, exit);
                let state = self.locked(held).expect("original Flat remains protected");
                let disposition = state.remove(boundary.held);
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
