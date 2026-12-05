//! Real closed Candidate publication and exact Recoverable disposition exits.

use super::super::FlatTurn;
use limen_treaty::model::{ByteRange, PageCount, PageOffset, PageRange};

use super::super::{
    Error, Flat, FlatDelete, FlatRetirement, HeldAt, HoldingInsertion, MaintenanceControl,
    MaintenanceRequest, MaintenanceRequestId, MaintenanceResult, Phase, State, TurnAccess,
    TurnMode, TurnWorkspace,
    maintenance::{Settlement, request::Control},
};
use super::{
    ContentBoundary, ContentDecisionId, ContentDisposition, ContentEvidence, ContentExit,
    ContentHolding, ContentPublication, RecoveryHolding, RecoveryPermit, RecoveryReference,
    RecoveryRole,
    index::{ContentCancellation, ContentCommit},
};
use crate::{
    basis::{
        cage::{Directory, ObjectSlot, Published},
        cell::{
            AccessId, AccessPreparation, AccessRequest, Cell, CellId, CellObject, CellOrigin,
            CellPermit, CellRef, CellReturn, CellSlot, MaintenanceId,
            construction::InitializedCell,
        },
        pend::{HOLDING_TURNS, HoldingAccess, initial::Handle},
    },
    metal::memory::allocator::treaty::MappedStorage,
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
        index.publish_commit(turn, at, holding, commit);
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
        assert_eq!(holding.disposition(), ContentDisposition::Candidate);
        if let Some(cancellation) = cancellation {
            index.publish_cancel(turn, at, holding, cancellation);
        }
        self.detach_content(at);
    }

    // The original content obligation is settled before the address index
    // can return the sole Cell. All steps remain in the same Flat Turn.
    fn detach_content(&mut self, at: HeldAt) {
        let content = &mut self.original_mut(at).expect("original Holding").content;
        assert!(
            content
                .as_ref()
                .is_some_and(|content| content.prepared.is_none())
        );
        *content = None;
    }
}

impl Flat {
    pub(in crate::basis::flat) fn plan_content_access_locked<'turn>(
        &self,
        held: &mut TurnAccess<'turn>,
        boundary: ContentBoundary,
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
        boundary: ContentBoundary,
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

    /// Prepare cleared bytes outside ordinary Turns and jointly create the
    /// actual closed Cell and exact Candidate without an Open aperture.
    /// The independently preaccepted withdrawal uses the retained Flat
    /// retirement owner if the creating actor disappears.
    pub fn create_candidate(
        &self,
        page: PageOffset,
        construction: &'static CellOrigin,
        slot: &'static CellSlot,
        spending: Handle,
        material: MappedStorage<'static>,
        hold: &RecoveryHolding,
        content: &RecoveryHolding,
        current: &RecoveryHolding,
        withdrawal: RecoveryReference,
        request: &'static MaintenanceRequest,
        mode: TurnMode,
    ) -> Result<(HeldAt, MaintenanceId, MaintenanceRequestId), (MappedStorage<'static>, Error)>
    {
        let range = match self.candidate_range(page, &material) {
            Ok(range) => range,
            Err(error) => return Err((material, error)),
        };
        let mut cleared = Some(InitializedCell::cleared(material));
        let result = (|| -> Result<_, Error> {
            let mut workspace = TurnWorkspace::<14>::new();
            let mut plan = workspace.plan();
            plan.insert(&self.slot.state).expect("original Flat");
            construction.plan_initial_cell(&mut plan, slot, spending)?;
            hold.plan(&mut plan)?;
            content.plan(&mut plan)?;
            current.plan(&mut plan)?;
            withdrawal.plan(&mut plan)?;
            request.plan(&mut plan);
            plan.acquire(mode, |held| {
                let (placement, current, ticket) = self.preflight_candidate(
                    held, range, hold, content, current, withdrawal, request,
                )?;
                let candidate = construction.preflight_initial_cell(
                    held,
                    slot,
                    spending,
                    cleared.as_ref().expect("unpublished original bytes"),
                )?;
                let (cell, round) = candidate.publish_candidate(
                    held,
                    cleared.take().expect("preflighted original bytes"),
                    current.reference().physical(),
                );
                Ok(self.commit_candidate(held, placement, cell, round, ticket, current))
            })?
        })();
        result.map_err(|error| {
            (
                cleared
                    .expect("failed preflight retains original bytes")
                    .into_material(),
                error,
            )
        })
    }

    /// Construct a closed Candidate directly in its original shared
    /// publication. The Flat takes the unique disposition; the Cage retains
    /// its actual placed custody and independently funded return.
    pub fn create_shared_candidate(
        &self,
        page: PageOffset,
        home: Directory<'_>,
        object: &'static ObjectSlot<CellObject>,
        returning: &'static CellReturn,
        slot: &'static CellSlot,
        spending: Handle,
        material: MappedStorage<'static>,
        hold: &RecoveryHolding,
        content: &RecoveryHolding,
        current: &RecoveryHolding,
        withdrawal: RecoveryReference,
        request: &'static MaintenanceRequest,
        mode: TurnMode,
    ) -> Result<
        (
            Published<CellObject>,
            (HeldAt, MaintenanceId, MaintenanceRequestId),
        ),
        (MappedStorage<'static>, Error),
    > {
        let range = match self.candidate_range(page, &material) {
            Ok(range) => range,
            Err(error) => return Err((material, error)),
        };
        let mut cleared = Some(InitializedCell::cleared(material));
        let result = (|| -> Result<_, Error> {
            let mut workspace = TurnWorkspace::<18>::new();
            let mut plan = workspace.plan();
            plan.insert(&self.slot.state).expect("original Flat");
            spending.plan_initial_access(&mut plan)?;
            slot.plan(&mut plan);
            object.plan_publication(home, &mut plan);
            returning.plan(&mut plan);
            hold.plan(&mut plan)?;
            content.plan(&mut plan)?;
            current.plan(&mut plan)?;
            withdrawal.plan(&mut plan)?;
            request.plan(&mut plan);
            plan.acquire(mode, |held| {
                let (placement, current, ticket) = self.preflight_candidate(
                    held, range, hold, content, current, withdrawal, request,
                )?;
                let (published, (cell, round)) = slot.publish_shared_candidate(
                    held,
                    spending,
                    &mut cleared,
                    home,
                    object,
                    returning,
                    current.reference().physical(),
                )?;
                let candidate =
                    self.commit_candidate(held, placement, cell, round, ticket, current);
                Ok((published, candidate))
            })?
        })();
        result.map_err(|error| {
            (
                cleared
                    .expect("failed preflight retains original bytes")
                    .into_material(),
                error,
            )
        })
    }

    fn candidate_range(
        &self,
        page: PageOffset,
        material: &MappedStorage<'static>,
    ) -> Result<PageRange, Error> {
        let range = page.range(PageCount::new(1)).ok_or(Error::Scope)?;
        if !self.recovery_extent().covers(range)
            || material.physical().length().get() != self.granule.get()
            || !material
                .physical()
                .start()
                .get()
                .is_multiple_of(self.granule.get())
        {
            return Err(Error::Scope);
        }
        Ok(range)
    }

    fn preflight_candidate<'turn>(
        &self,
        held: &mut TurnAccess<'turn>,
        range: PageRange,
        hold: &RecoveryHolding,
        content: &RecoveryHolding,
        current: &RecoveryHolding,
        withdrawal: RecoveryReference,
        request: &'static MaintenanceRequest,
    ) -> Result<
        (
            HoldingInsertion<'turn>,
            MaintenanceControl,
            MaintenanceRequestId,
        ),
        Error,
    > {
        self.check_recovery_role_locked(held, hold, RecoveryRole::CandidateHold, range)?;
        self.check_recovery_role_locked(
            held,
            content,
            RecoveryRole::ContentAuthority { discard: false },
            range,
        )?;
        let issue =
            self.check_recovery_role_locked(held, current, RecoveryRole::CurrentMaintain, range)?;
        withdrawal.validate_permit(
            held,
            issue,
            self.id,
            RecoveryPermit::for_settlement_release(self.id, self.recovery_extent()),
        )?;
        let turn = FlatTurn::new(held);
        let state = self.locked(held)?;
        state.recovery_return()?;
        let placement = state.prepare_interval(turn, range)?;
        let current = MaintenanceControl::recovery(*current, issue);
        let ticket = request.preflight(held)?;
        Ok((placement, current, ticket))
    }

    fn commit_candidate<'turn>(
        &self,
        held: &mut TurnAccess<'turn>,
        placement: HoldingInsertion<'turn>,
        cell: Cell,
        round: MaintenanceId,
        ticket: MaintenanceRequestId,
        current: MaintenanceControl,
    ) -> (HeldAt, MaintenanceId, MaintenanceRequestId) {
        let turn = FlatTurn::new(held);
        let at = placement.at();
        let id = cell.id();
        let state = self.locked(held).expect("preflighted original Flat");
        let published = state.publish_candidate(turn, placement, cell, ticket);
        assert_eq!(published, at);
        ticket.start_independent(held, at, id, round, Control::Candidate(current.reference()));
        (at, round, ticket)
    }

    /// Ordinary byte access is possible only for the exact currently
    /// published Resident, under independent SELECT and Cell byte rights.
    pub fn select_recoverable(
        &self,
        at: HeldAt,
        publication: ContentPublication,
        select: &RecoveryHolding,
        authority: &'static CellOrigin,
        range: ByteRange,
        request: impl Into<AccessRequest>,
        receiver: &'static AccessPreparation,
        mode: TurnMode,
    ) -> Result<AccessId, Error> {
        let request = request.into();
        let cell = self.reference(at)?;
        let mut workspace = TurnWorkspace::<6>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.slot.state).expect("original Flat");
        select.plan(&mut plan)?;
        authority.plan_access_preparation(&mut plan, cell, receiver);
        plan.acquire(mode, |held| {
            self.check_resident_selection(held, at, cell, publication, select)?;
            Ok(authority.prepare_locked(held, cell, range, request, receiver)?)
        })?
    }

    /// The content publication is a logical gate, not physical authority.
    /// Both this exact Resident and the original Cell Pend must admit SELECT.
    pub fn select_recoverable_shared(
        &self,
        at: HeldAt,
        publication: ContentPublication,
        select: &RecoveryHolding,
        physical: HoldingAccess<CellPermit>,
        range: ByteRange,
        request: AccessRequest,
        receiver: &'static AccessPreparation,
        mode: TurnMode,
    ) -> Result<AccessId, Error> {
        let cell = self.reference(at)?;
        let mut workspace = TurnWorkspace::<{ 5 + HOLDING_TURNS }>::new();
        let mut plan = workspace.plan();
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
        cell: CellRef,
        publication: ContentPublication,
        select: &RecoveryHolding,
    ) -> Result<(), Error> {
        let state = self.locked(held)?;
        state.check_open()?;
        let holding = state.original(at)?;
        if holding.cell.id() != cell.id()
            || holding.content.as_ref().map(ContentHolding::disposition)
                != Some(ContentDisposition::Resident(publication))
        {
            return Err(Error::Scope);
        }
        let extent = holding.range;
        self.check_recovery_role_locked(held, select, RecoveryRole::Select, extent)?;
        Ok(())
    }

    fn recovery_control(
        &self,
        held: &mut TurnAccess<'_>,
        holding: &RecoveryHolding,
    ) -> Result<MaintenanceControl, Error> {
        let issue = self.recovery_issue_locked(held)?;
        Ok(MaintenanceControl::recovery(*holding, issue))
    }

    /// Commit the actual Cell reopen and exact current Restore/Resume
    /// decision in the same Turn. Candidate bytes cannot escape earlier.
    pub fn open_content(
        &self,
        boundary: ContentBoundary,
        ticket: MaintenanceRequestId,
        current: &RecoveryHolding,
        decision: ContentDecisionId,
        evidence: &ContentEvidence,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.with_holding_plan::<7, _>(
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
                self.finish_controlled_exit(
                    held,
                    boundary.held,
                    cell,
                    boundary.maintenance,
                    boundary.after,
                    ticket,
                    control,
                    MaintenanceResult::Opened,
                )?;
                let turn = FlatTurn::new(held);
                let state = self.locked(held).expect("preflighted original Flat");
                let (content, holding) = state
                    .content_and_holding_mut(boundary.held)
                    .expect("preflighted original content");
                content.publish_commit(turn, boundary.held, holding, commit);
                Ok(())
            },
        )
    }

    /// Settle a Resident only with its exact accepted Preserve/Discard
    /// evidence and independently live RELEASE. Advertise the original
    /// Cell to its actual prepaid retirement owner in the same commit.
    pub fn release_content(
        &self,
        boundary: ContentBoundary,
        ticket: MaintenanceRequestId,
        current: &RecoveryHolding,
        release: &RecoveryHolding,
        decision: ContentDecisionId,
        evidence: &ContentEvidence,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let (_, returning) = self.recovery_exit(boundary.held)?;
        self.with_holding_plan::<10, _>(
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
                ) || (state.phase() == Phase::Shutting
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
                let commit = content.plan_commit(
                    boundary.held,
                    holding,
                    state.phase(),
                    phase,
                    boundary,
                    decision,
                    ContentExit::Release,
                    evidence,
                )?;
                self.finish_controlled_exit(
                    held,
                    boundary.held,
                    cell,
                    boundary.maintenance,
                    boundary.after,
                    ticket,
                    control,
                    MaintenanceResult::Released,
                )?;
                let turn = FlatTurn::new(held);
                let state = self.locked(held).expect("preflighted original Flat");
                state.finish_content_release(turn, boundary.held, commit);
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
        boundary: ContentBoundary,
        ticket: MaintenanceRequestId,
        delete: FlatDelete,
        decision: ContentDecisionId,
        evidence: &ContentEvidence,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let (owner, returning) = self.recovery_exit(boundary.held)?;
        self.with_holding_plan::<7, _>(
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
                if !matches!(holding.disposition(), ContentDisposition::Resident(_)) {
                    return Err(Error::Scope);
                }
                let commit = content.plan_commit(
                    boundary.held,
                    holding,
                    state.phase(),
                    phase,
                    boundary,
                    decision,
                    ContentExit::Release,
                    evidence,
                )?;
                self.finish_settlement(
                    held,
                    boundary.held,
                    cell,
                    boundary.maintenance,
                    boundary.after,
                    ticket,
                    Settlement::Delete(delete),
                )?;
                let turn = FlatTurn::new(held);
                let state = self.locked(held).expect("preflighted original Flat");
                state.finish_content_release(turn, boundary.held, commit);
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
        boundary: ContentBoundary,
        ticket: MaintenanceRequestId,
        delete: FlatDelete,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let (owner, returning) = self.recovery_exit(boundary.held)?;
        self.with_holding_plan::<5, _>(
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
                if holding.disposition() != ContentDisposition::Candidate {
                    return Err(Error::Scope);
                }
                let cancellation = content.plan_cancel(turn, boundary.held, holding, boundary)?;
                self.finish_settlement(
                    held,
                    boundary.held,
                    cell,
                    boundary.maintenance,
                    boundary.after,
                    ticket,
                    Settlement::CandidateWithdrawal(delete),
                )?;
                let turn = FlatTurn::new(held);
                let state = self.locked(held).expect("preflighted original Flat");
                state.finish_candidate_withdrawal(turn, boundary.held, cancellation);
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
