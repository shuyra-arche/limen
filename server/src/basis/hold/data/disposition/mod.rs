//! A Resident can be selected only after the original joint Open.
//! Candidate creation and final withdrawal retain separate physical duties.
mod candidate;
mod retirement;
pub(in crate::basis::hold) use retirement::SettledContent;

use crate::basis::hold::TurnScope;
use metal::model::ByteRange;

use crate::basis::hold::data::{
    Boundary, CareResult, ContentCancellation, ContentCommit, DecisionId, Evidence, Publication,
    RecoveryHolding, RecoveryRole,
};
use crate::basis::hold::{
    CareControl, CareRequestId, Error, Flat, HeldAt, TurnAccess, TurnMode, TurnWorkspace,
};
use crate::basis::{
    cage::consent::{RECEIPT_PINS, RECEIPT_TURNS},
    material::{CellLocator, CellPermit, grip},
    pend::{HOLDING_PINS, HOLDING_TURNS, HoldingAccess},
};

impl Flat {
    pub(in crate::basis) fn plan_content_access_locked<'turn>(
        &self,
        held: &mut TurnAccess<'turn>,
        boundary: Boundary,
    ) -> Result<Option<ContentCancellation<'turn>>, Error> {
        let turn = TurnScope::new(held);
        let state = self.locked(held)?;
        let slot = state.original(boundary.held)?;
        if !state.recoverable()? {
            return Ok(None);
        }
        let data = slot.data().ok_or(Error::Scope)?;
        let index = state.content_index()?;
        Ok(data.plan_cancel(index, turn, boundary.held, boundary)?)
    }

    pub(in crate::basis) fn publish_content_access_locked<'turn>(
        &self,
        held: &mut TurnAccess<'turn>,
        boundary: Boundary,
        cancellation: Option<ContentCancellation<'turn>>,
    ) {
        if let Some(cancellation) = cancellation {
            let turn = TurnScope::new(held);
            let (index, data) = self
                .locked(held)
                .expect("preflighted original Flat")
                .decisions_and_data_mut(boundary.held)
                .expect("preflighted original content");
            data.publish_cancel(index, turn, boundary, cancellation);
        }
    }

    /// The content publication is a logical gate, not physical authority.
    /// Both this exact Resident and the original Cell Pend must admit SELECT.
    pub fn select_recoverable_shared(
        &self,
        at: HeldAt,
        publication: Publication,
        select: &RecoveryHolding,
        physical: HoldingAccess<CellPermit>,
        range: ByteRange,
        request: grip::Spec,
        receiver: &'static grip::Palm,
        mode: TurnMode,
    ) -> Result<grip::Id, Error> {
        let cell = self.reference(at)?;
        let mut workspace = TurnWorkspace::<{ 3 + RECEIPT_TURNS + HOLDING_TURNS }>::new();
        let mut pins = [const { None }; RECEIPT_PINS + HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        self.id.storage().plan(&mut plan);
        select.plan(&mut plan)?;
        receiver.plan_shared(&mut plan, cell, physical)?;
        plan.acquire(mode, |held| {
            self.check_resident_selection(held, at, cell, publication, select)?;
            Ok(receiver.prepare_shared(held, cell, range, request, physical)?)
        })?
    }

    fn check_resident_selection(
        &self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        cell: CellLocator,
        publication: Publication,
        select: &RecoveryHolding,
    ) -> Result<(), Error> {
        let state = self.locked(held)?;
        state.check_open()?;
        let slot = state.original(at)?;
        if slot.cell.id() != cell.id() || slot.publication(at.flat()) != Some(publication) {
            return Err(Error::Scope);
        }
        let extent = slot.range;
        self.check_recovery_role_locked(held, select, RecoveryRole::Select, extent)?;
        Ok(())
    }

    /// Commit the actual Cell reopen and exact current Restore/Resume
    /// decision in the same Turn. Candidate bytes cannot escape earlier.
    pub fn open_content(
        &self,
        boundary: Boundary,
        ticket: CareRequestId,
        current: &RecoveryHolding,
        decision: DecisionId,
        evidence: &Evidence,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.with_slot_plan::<{ 3 + 2 * RECEIPT_TURNS }, { 2 * RECEIPT_PINS }, _>(
            boundary.held,
            mode,
            |plan| {
                ticket.plan(plan);
                current.plan(plan)?;
                evidence.plan(plan)?;
                Ok(())
            },
            |held, cell| {
                self.locked(held)?.check_open()?;
                let control = self.recovery_control(held, current)?;
                let commit =
                    self.plan_content_exit(held, cell, boundary, decision, evidence, None)?;
                let exit = self.check_controlled_exit(
                    held,
                    cell,
                    boundary,
                    ticket,
                    control,
                    commit.result(),
                )?;
                Self::commit_cell_exit(held, cell, &exit)?;
                let turn = TurnScope::new(held);
                let state = self.locked(held).expect("preflighted original Flat");
                let (index, data) = state
                    .decisions_and_data_mut(boundary.held)
                    .expect("preflighted original content");
                data.publish_commit(index, turn, boundary, commit);
                self.finish_open(held, exit);
                Ok(())
            },
        )
    }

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
