//! Real closed Candidate publication and exact Recoverable disposition exits.

use crate::basis::flat::FlatTurn;
use limen_treaty::model::ByteRange;

use crate::basis::flat::data::{
    Boundary, ContentExit, DecisionId, Evidence, Publication, RecoveryHolding, RecoveryRole,
    Residence, index::ContentCancellation,
};
use crate::basis::flat::{
    CareRequestId, CareResult, Error, Flat, HeldAt, TurnAccess, TurnMode, TurnWorkspace,
};
use crate::basis::{
    cage::consent::{RECEIPT_PINS, RECEIPT_TURNS},
    cell::{CellLocator, CellPermit, UseId, UseReceiver, UseRequest},
    pend::{HOLDING_PINS, HOLDING_TURNS, HoldingAccess},
};

impl Flat {
    pub(in crate::basis::flat) fn plan_content_access_locked<'turn>(
        &self,
        held: &mut TurnAccess<'turn>,
        boundary: Boundary,
    ) -> Result<Option<ContentCancellation<'turn>>, Error> {
        let turn = FlatTurn::new(held);
        let state = self.locked(held)?;
        if state.check_ordinary().is_ok() {
            return Ok(None);
        }
        let (content, holding) = state.content_and_holding(boundary.held)?;
        Ok(content.plan_cancel(turn, boundary.held, holding, boundary)?)
    }

    pub(in crate::basis::flat) fn publish_content_access_locked<'turn>(
        &self,
        held: &mut TurnAccess<'turn>,
        boundary: Boundary,
        cancellation: Option<ContentCancellation<'turn>>,
    ) {
        if let Some(cancellation) = cancellation {
            let turn = FlatTurn::new(held);
            let (content, holding) = self
                .locked(held)
                .expect("preflighted original Flat")
                .content_and_holding_mut(boundary.held)
                .expect("preflighted original content");
            content.publish_cancel(turn, boundary.held, holding, cancellation);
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
        request: UseRequest,
        receiver: &'static UseReceiver,
        mode: TurnMode,
    ) -> Result<UseId, Error> {
        let cell = self.reference(at)?;
        let mut workspace = TurnWorkspace::<{ 3 + RECEIPT_TURNS + HOLDING_TURNS }>::new();
        let mut pins = [const { None }; RECEIPT_PINS + HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        plan.insert(&self.slot.state).expect("original Flat");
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
        let holding = state.original(at)?;
        if holding.cell.id() != cell.id()
            || holding.residence() != Some(Residence::Resident(publication))
        {
            return Err(Error::Scope);
        }
        let extent = holding.range;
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
        self.with_holding_plan::<{ 3 + 2 * RECEIPT_TURNS }, { 2 * RECEIPT_PINS }, _>(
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
                let phase = cell.maintenance_phase(held, boundary.maintenance)?;
                let state = self.locked(held)?;
                let binding = state.content_index()?.evidence(decision, state.phase())?;
                let evidence = binding.resolve(held, evidence)?;
                let state = self.locked(held)?;
                let (content, holding) = state.content_and_holding(boundary.held)?;
                let commit = content.plan_commit(
                    boundary.held,
                    holding,
                    state.phase(),
                    phase,
                    boundary,
                    decision,
                    ContentExit::Open,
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
                    CareResult::Opened,
                )?;
                Self::commit_cell_exit(held, cell, &exit)?;
                let turn = FlatTurn::new(held);
                let state = self.locked(held).expect("preflighted original Flat");
                let (content, holding) = state
                    .content_and_holding_mut(boundary.held)
                    .expect("preflighted original content");
                content.publish_commit(turn, boundary.held, holding, commit);
                self.finish_request(held, exit);
                Ok(())
            },
        )
    }
}
