//! Real closed Candidate publication and exact Recoverable disposition exits.

use limen_treaty::model::{ByteRange, PageCount, PageOffset, PageRange};

use super::{
    AccessId, AccessPreparation, CellConstruction, Error, Flat, FlatDelete, HeldAt, HoldingId,
    MaintenanceControl, MaintenanceId, MaintenanceRequest, MaintenanceRequestId, Phase,
    RecoveryHolding, RecoveryPermit, RecoveryRole, Rights, TurnAccess, TurnMode, TurnWorkspace,
    content::{
        ContentBoundary, ContentCancellation, ContentDecisionId, ContentDisposition,
        ContentEvidence, ContentExit, ContentHolding, ContentPublication,
    },
};
use super::{MaintenanceResult, maintenance::request::Control};
use crate::{
    basis::{
        cell::{CellSlot, construction::ClearedCell},
        pend::{first_issue::Reference, initial::Handle},
    },
    metal::{identity::treaty::Generation, memory::allocator::treaty::MappedStorage},
};

pub type RecoveryReference = Reference<super::FlatId, RecoveryPermit>;

impl Flat {
    pub(super) fn plan_content_access_locked(
        &self,
        held: &mut TurnAccess<'_>,
        boundary: ContentBoundary,
    ) -> Result<Option<ContentCancellation>, Error> {
        let state = self.locked(held)?;
        if state.check_ordinary().is_ok() {
            return Ok(None);
        }
        let (content, holding) = state.content_and_holding(boundary.held)?;
        Ok(content.plan_cancel(holding, boundary)?)
    }

    pub(super) fn publish_content_access_locked(
        &self,
        held: &mut TurnAccess<'_>,
        boundary: ContentBoundary,
        cancellation: Option<ContentCancellation>,
    ) {
        if let Some(cancellation) = cancellation {
            let (content, holding) = self
                .locked(held)
                .expect("preflighted original Flat")
                .content_and_holding_mut(boundary.held)
                .expect("preflighted original content");
            content.publish_cancel(holding, cancellation);
        }
    }

    pub(super) fn recovery_extent(&self) -> PageRange {
        PageOffset::new(0)
            .range(self.pages)
            .expect("published nonempty Flat")
    }

    /// Prepare cleared bytes outside ordinary Turns and jointly create the
    /// actual closed Cell and exact Candidate without an Open aperture.
    /// The independently preaccepted withdrawal uses the retained Flat
    /// retirement owner if the creating actor disappears.
    pub fn create_candidate(
        &self,
        page: PageOffset,
        construction: &'static CellConstruction,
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
        let Some(range) = page.range(PageCount::new(1)) else {
            return Err((material, Error::Scope));
        };
        if !self.recovery_extent().covers(range)
            || material.physical().length().get() != self.granule.get()
            || !material
                .physical()
                .start()
                .get()
                .is_multiple_of(self.granule.get())
        {
            return Err((material, Error::Scope));
        }
        let mut cleared = Some(ClearedCell::new(material));
        let result = (|| -> Result<_, Error> {
            let mut workspace = TurnWorkspace::<10>::new();
            let mut plan = workspace.plan();
            plan.insert(&self.slot.state).expect("original Flat");
            construction.plan_initial_cell(&mut plan, slot, spending)?;
            hold.plan(&mut plan)?;
            content.plan(&mut plan)?;
            current.plan(&mut plan)?;
            withdrawal.plan(&mut plan)?;
            request.plan(&mut plan);
            plan.acquire(mode, |held| {
                self.check_recovery_role_locked(held, hold, RecoveryRole::CandidateHold, range)?;
                self.check_recovery_role_locked(
                    held,
                    content,
                    RecoveryRole::ContentAuthority { discard: false },
                    range,
                )?;
                let issue = self.check_recovery_role_locked(
                    held,
                    current,
                    RecoveryRole::CurrentMaintain,
                    range,
                )?;
                withdrawal.validate_permit(
                    held,
                    issue,
                    self.id,
                    RecoveryPermit::for_settlement_release(self.id, self.recovery_extent()),
                )?;
                let state = self.locked(held)?;
                state.recovery_return()?;
                let placement = state.prepare_interval(range)?;
                let key = state.entries.next_key().map_err(super::reserve_error)?;
                let serial = Generation::next(state.last_holding).ok_or(Error::Exhausted)?;
                let at = HeldAt {
                    flat: self.id,
                    start: page,
                    holding: HoldingId(key, serial),
                };
                let candidate = construction.preflight_initial_cell(
                    held,
                    slot,
                    spending,
                    cleared.as_ref().expect("unpublished original bytes"),
                )?;
                let current = MaintenanceControl::recovery(*current, issue);
                let ticket = request.preflight(held)?;
                let original_cell = candidate.id();

                let (cell, round) = candidate.publish_candidate(
                    held,
                    cleared.take().expect("preflighted original bytes"),
                    current.reference().physical(),
                );
                let state = self.locked(held).expect("preflighted original Flat");
                let published = state.publish(placement, range, cell);
                assert_eq!(published, at);
                state
                    .entries
                    .get_mut(key)
                    .expect("new Candidate Holding")
                    .content = Some(ContentHolding::candidate(at));
                self.bind_request(held, at, ticket);
                ticket.start_independent(
                    held,
                    at,
                    original_cell,
                    round,
                    Control::Candidate(current.reference()),
                );
                Ok((at, round, ticket))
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

    /// Ordinary byte access is possible only for the exact currently
    /// published Resident, under independent SELECT and Cell byte rights.
    pub fn select_recoverable(
        &self,
        at: HeldAt,
        publication: ContentPublication,
        select: &RecoveryHolding,
        authority: &'static CellConstruction,
        range: ByteRange,
        rights: Rights,
        receiver: &'static AccessPreparation,
        mode: TurnMode,
    ) -> Result<AccessId, Error> {
        let cell = self.reference(at)?;
        let mut workspace = TurnWorkspace::<5>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.slot.state).expect("original Flat");
        select.plan(&mut plan)?;
        authority.plan_access_preparation(&mut plan, cell, receiver);
        plan.acquire(mode, |held| {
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
            Ok(authority.prepare_locked(held, cell, range, rights, receiver)?)
        })?
    }

    fn recovery_control(
        &self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        holding: &RecoveryHolding,
    ) -> Result<MaintenanceControl, Error> {
        let issue = self.recovery_issue_locked(held)?;
        self.check_recovery_maintenance_access_locked(held, at, holding, issue)?;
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
        self.with_holding_plan::<5, _>(
            boundary.held,
            mode,
            |plan| {
                ticket.plan(plan);
                current.plan(plan)?;
                evidence.plan(plan).expect("prepaid content evidence Turn");
                Ok(())
            },
            |held, cell| {
                self.locked(held)?.check_open()?;
                let control = self.recovery_control(held, boundary.held, current)?;
                let phase = cell.maintenance_phase(held, boundary.maintenance)?;
                let binding = self.locked(held)?.content_index()?.evidence(decision)?;
                let evidence = binding.resolve(held, evidence)?;
                let state = self.locked(held)?;
                let (content, holding) = state.content_and_holding(boundary.held)?;
                let commit = content.plan_commit(
                    holding,
                    state.phase,
                    phase,
                    boundary,
                    decision,
                    ContentExit::Open,
                    evidence,
                )?;
                self.finish_maintenance_held(
                    held,
                    boundary.held,
                    cell,
                    boundary.maintenance,
                    boundary.after,
                    ticket,
                    Some(control.reference()),
                    MaintenanceResult::Opened,
                )?;
                let state = self.locked(held).expect("preflighted original Flat");
                let (content, holding) = state
                    .content_and_holding_mut(boundary.held)
                    .expect("preflighted original content");
                content.publish_commit(holding, commit);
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
        let owner = self.recovery_return_owner()?;
        let returning = owner.recovery_returns();
        self.with_holding_plan::<7, _>(
            boundary.held,
            mode,
            |plan| {
                ticket.plan(plan);
                current.plan(plan)?;
                release.plan(plan)?;
                evidence.plan(plan).expect("prepaid content evidence Turn");
                returning.plan(plan);
                Ok(())
            },
            |held, cell| {
                let control = self.recovery_control(held, boundary.held, current)?;
                let issue = self.recovery_issue_locked(held)?;
                let permit = release.resolve(held, issue, self.id)?;
                let state = self.locked(held)?;
                let extent = state.original(boundary.held)?.range;
                let role = permit.role();
                if !matches!(
                    role,
                    RecoveryRole::CurrentRelease | RecoveryRole::SettlementRelease
                ) || (state.phase == Phase::Shutting && role != RecoveryRole::SettlementRelease)
                {
                    return Err(Error::Scope);
                }
                self.check_recovery_role_locked(held, release, role, extent)?;
                returning.check_empty(held)?;
                let phase = cell.maintenance_phase(held, boundary.maintenance)?;
                let binding = self.locked(held)?.content_index()?.evidence(decision)?;
                let evidence = binding.resolve(held, evidence)?;
                let state = self.locked(held)?;
                let (content, holding) = state.content_and_holding(boundary.held)?;
                let commit = content.plan_commit(
                    holding,
                    state.phase,
                    phase,
                    boundary,
                    decision,
                    ContentExit::Release,
                    evidence,
                )?;
                self.finish_maintenance_held(
                    held,
                    boundary.held,
                    cell,
                    boundary.maintenance,
                    boundary.after,
                    ticket,
                    Some(control.reference()),
                    MaintenanceResult::Released,
                )?;
                let state = self.locked(held).expect("preflighted original Flat");
                let (content, holding) = state
                    .content_and_holding_mut(boundary.held)
                    .expect("preflighted original content");
                content.publish_commit(holding, commit);
                let disposition = state.remove(boundary.held);
                returning.receive(held, disposition);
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
        let owner = self.recovery_return_owner()?;
        let returning = owner.recovery_returns();
        self.with_holding_plan::<6, _>(
            boundary.held,
            mode,
            |plan| {
                delete.plan(plan);
                ticket.plan(plan);
                evidence.plan(plan).expect("prepaid content evidence Turn");
                returning.plan(plan);
                Ok(())
            },
            |held, cell| {
                delete.check_accepted(held, self.id)?;
                delete.check_recovery_withdrawal(held, self.id, owner)?;
                let extent = self.locked(held)?.check_retirement_cursor(boundary.held)?;
                returning.check_empty(held)?;
                let phase = cell.maintenance_phase(held, boundary.maintenance)?;
                let binding = self.locked(held)?.content_index()?.evidence(decision)?;
                let evidence = binding.resolve(held, evidence)?;
                let state = self.locked(held)?;
                let (content, holding) = state.content_and_holding(boundary.held)?;
                if !matches!(holding.disposition(), ContentDisposition::Resident(_)) {
                    return Err(Error::Scope);
                }
                let commit = content.plan_commit(
                    holding,
                    state.phase,
                    phase,
                    boundary,
                    decision,
                    ContentExit::Release,
                    evidence,
                )?;
                self.finish_maintenance_held(
                    held,
                    boundary.held,
                    cell,
                    boundary.maintenance,
                    boundary.after,
                    ticket,
                    None,
                    MaintenanceResult::Released,
                )?;
                let state = self.locked(held).expect("preflighted original Flat");
                let (content, holding) = state
                    .content_and_holding_mut(boundary.held)
                    .expect("preflighted original content");
                content.publish_commit(holding, commit);
                let disposition = state.remove(boundary.held);
                state.next_retirement = extent.end();
                returning.receive(held, disposition);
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
        let owner = self.recovery_return_owner()?;
        let returning = owner.recovery_returns();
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
                returning.check_empty(held)?;
                let state = self.locked(held)?;
                let (content, holding) = state.content_and_holding(boundary.held)?;
                if holding.disposition() != ContentDisposition::Candidate {
                    return Err(Error::Scope);
                }
                let cancellation = content.plan_cancel(holding, boundary)?;
                self.finish_maintenance_held(
                    held,
                    boundary.held,
                    cell,
                    boundary.maintenance,
                    boundary.after,
                    ticket,
                    None,
                    MaintenanceResult::Released,
                )?;
                let state = self.locked(held).expect("preflighted original Flat");
                if let Some(cancellation) = cancellation {
                    let (content, holding) = state
                        .content_and_holding_mut(boundary.held)
                        .expect("preflighted original content");
                    content.publish_cancel(holding, cancellation);
                }
                let disposition = state.remove(boundary.held);
                returning.receive(held, disposition);
                Ok(())
            },
        )
    }

    fn recovery_return_owner(&self) -> Result<&'static super::FlatRetirement, Error> {
        self.slot.state.acquire(|state| {
            state.check_instance(self.id)?;
            state.recovery_return()
        })?
    }
}
