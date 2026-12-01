//! The one inline Usage projection and its native access lifecycle.

use super::super::{Binding, ContextId, Error, NestId, NestWorker, Phase};
use super::super::{ContextPermit, ProtectCompletion, ProtectId, ProtectOutcome, State};
use super::{ActiveWork, MappingId, Placement};
use crate::{
    basis::{
        cell::{
            self, AcceptedAccess, AccessConsumer, AccessCursor, AccessId, AccessPreparation,
            PreparedAccess, Rights,
            table::{CellPage, TableError},
        },
        pend::{HOLDING_TURNS, HoldingAccess, MAX_DEPTH, Registration, UseTarget},
    },
    metal::{
        identity::treaty::Key,
        memory::mmu::{
            internal::{LocalTranslation, PAGE_BYTES, TranslationPhase},
            treaty::LeafAccess,
        },
        sync::treaty::{TurnAcquireError, TurnMode, TurnWorkspace},
    },
};
use core::ptr;
use limen_treaty::model::NestRange;

/// Selection by the original address owner of one additional CPU projection
/// and one revision. The receiving processor validates the operation holding
/// together with the live projection dependencies when admitting the change.
#[derive(Clone, Copy)]
pub struct ProtectRequest {
    completion: Option<&'static ProtectCompletion>,
    id: ProjectionId,
    revision: u64,
    rights: Rights,
    permit: HoldingAccess<ContextPermit>,
}

impl ProtectRequest {
    pub fn with_completion(self, receiver: &'static ProtectCompletion) -> Self {
        Self {
            completion: Some(receiver),
            ..self
        }
    }

    pub fn context(self) -> ContextId {
        self.id.context()
    }
}

/// One independently identified Projection between the exact endpoints.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProjectionId {
    pub(super) mapping: MappingId,
    pub(super) context: ContextId,
    pub(super) position: Key<()>,
}

impl ProjectionId {
    pub fn mapping(self) -> MappingId {
        self.mapping
    }
    pub fn context(self) -> ContextId {
        self.context
    }
    fn accepts_target(nest: NestId, target: UseTarget) -> bool {
        nest.use_identity::<Self>(target).is_some()
    }
    pub(super) fn target(self) -> UseTarget {
        NestId::use_target::<Self>(Key::new(
            self.mapping.nest(),
            self.position.slot(),
            self.position.generation(),
        ))
    }

    pub fn consumer(self) -> AccessConsumer {
        AccessConsumer(self.target())
    }
}

fn leaf(rights: Rights) -> Result<LeafAccess, cell::Error> {
    match rights {
        Rights::READ => Ok(LeafAccess::ReadOnly),
        Rights::READ_WRITE => Ok(LeafAccess::ReadWrite),
        Rights::READ_EXECUTE => Ok(LeafAccess::ReadExecute),
        _ => Err(cell::Error::Access),
    }
}

fn rights(access: LeafAccess) -> Rights {
    match access {
        LeafAccess::ReadOnly => Rights::READ,
        LeafAccess::ReadWrite => Rights::READ_WRITE,
        LeafAccess::ReadExecute => Rights::READ_EXECUTE,
    }
}

pub(super) fn cpu_projection_input(
    receiver: &'static AccessPreparation,
    access: AccessId,
) -> Result<(PreparedAccess, LeafAccess), cell::Error> {
    let input = receiver.discover(access)?;
    let physical = input.physical();
    if !physical.length().get().is_multiple_of(PAGE_BYTES) {
        return Err(cell::Error::Access);
    }
    if !physical.start().get().is_multiple_of(PAGE_BYTES) {
        return Err(cell::Error::Scope);
    }
    let leaf = leaf(input.rights())?;
    Ok((input, leaf))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectionPhase {
    Installing,
    Active,
    Protecting,
    Removing,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectionProgress {
    /// This revision had a synchronized native effect and open continuous
    /// gates at the joint check. Subsequent use has its own admission contract.
    Active,
    Pending,
    Removed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProjectionObservation {
    pub placement: Placement,
    pub range: NestRange,
    pub rights: Rights,
    pub access: AccessId,
    pub revision: u64,
    pub target: Option<(u64, Rights)>,
    pub target_access: Option<AccessId>,
    pub phase: ProjectionPhase,
}

struct Protection {
    completion: Option<&'static ProtectCompletion>,
    revision: u64,
    rights: Rights,
    replacement: Option<AcceptedAccess>,
}

pub(in super::super) struct Projection {
    pub(super) rights: Rights,
    pub(super) access: AcceptedAccess,
    pub(super) revision: u64,
    target: Option<Protection>,
    pub(super) retirement: Option<&'static super::ProjectionRetirement>,
    pub(super) phase: ProjectionPhase,
    pub(super) authorization: Option<Registration>,
    // Taken only by the exclusive local owner into its persistent work
    // position while advancing this exact native effect.
    translation: Option<LocalTranslation<CellPage>>,
}

impl Projection {
    pub(super) fn installing(
        rights: Rights,
        access: AcceptedAccess,
        authorization: Option<Registration>,
        translation: impl Into<Option<LocalTranslation<CellPage>>>,
    ) -> Self {
        Self {
            rights,
            access,
            authorization,
            translation: translation.into(),
            revision: 1,
            target: None,
            retirement: None,
            phase: ProjectionPhase::Installing,
        }
    }

    pub(super) fn protect_completion(
        &self,
        id: ProjectionId,
    ) -> Option<(ProtectId, &'static ProtectCompletion)> {
        let target = self.target.as_ref()?;
        Some((
            ProtectId {
                projection: id,
                revision: target.revision,
            },
            target.completion?,
        ))
    }

    pub(super) fn finish_access(
        &self,
        cell: &mut cell::CellTurn<'_>,
        id: ProjectionId,
        translation: &LocalTranslation<CellPage>,
    ) -> Result<(), Error> {
        if self.translation.is_some() {
            return Err(Error::State);
        }
        let replacement = self
            .target
            .as_ref()
            .and_then(|target| target.replacement.as_ref());
        if translation.phase() != TranslationPhase::Removed {
            return Err(Error::Cell(cell::Error::Access));
        }
        self.access
            .finish_locked(
                cell,
                id.consumer(),
                translation.physical(),
                rights(translation.access()),
                replacement,
            )
            .map_err(Error::Cell)
    }
}

pub(super) struct View<'a> {
    not_removing: &'a mut usize,
    pub(super) placement: Placement,
    pub(super) range: NestRange,
    pub(super) projection: &'a mut Projection,
}

impl View<'_> {
    pub(super) fn remove(&mut self) {
        if self.projection.phase != ProjectionPhase::Removing {
            self.projection.phase = ProjectionPhase::Removing;
            *self.not_removing -= 1;
        }
    }
}

impl Projection {
    pub(super) fn observation(
        &self,
        placement: Placement,
        range: NestRange,
    ) -> ProjectionObservation {
        ProjectionObservation {
            placement,
            range,
            rights: self.rights,
            access: self.access.id(),
            revision: self.revision,
            target: self
                .target
                .as_ref()
                .map(|target| (target.revision, target.rights)),
            target_access: self
                .target
                .as_ref()
                .and_then(|target| target.replacement.as_ref().map(AcceptedAccess::id)),
            phase: self.phase,
        }
    }
}

impl State {
    /// A cooperative Unit may enter either shared installation only while all
    /// original views are stable. Walk the paid Context list under the same Nest
    /// Turn as Unit publication/dispatch, without searching unrelated Mappings.

    pub(in crate::basis::nest) fn check_shared_dispatch(
        &mut self,
        context: super::super::ContextId,
    ) -> Result<(), Error> {
        let mut cursor = self.context_projection(context)?;
        while let Some(id) = cursor {
            let view = self.views.original(id)?;
            if view.projection.phase != ProjectionPhase::Active
                || !self.mappings.original(id.mapping())?.admits_project()
            {
                return Err(Error::Busy);
            }
            cursor = self.next_context_view(id)?;
        }
        Ok(())
    }
    fn close_revision(&mut self, id: ProjectionId, revision: u64) -> Result<(), Error> {
        let mut view = self.view(id)?;
        if view.projection.revision != revision {
            return Err(Error::State);
        }
        view.remove();
        Ok(())
    }

    pub(super) fn view(&mut self, id: ProjectionId) -> Result<View<'_>, Error> {
        let mapping = self.mappings.original(id.mapping())?;
        let (placement, range) = (mapping.placement, mapping.range);
        let projection = &mut self.views.original_mut(id)?.projection;
        let mut view = View {
            not_removing: &mut mapping.not_removing,
            placement,
            range,
            projection,
        };
        if mapping.explicitly_closed {
            view.remove();
        }
        Ok(view)
    }

    pub(in super::super) fn revoke_projection(
        &mut self,
        id: ProjectionId,
        authorization: Registration,
    ) -> Result<(), Error> {
        if !self.projection_grants(id)?.contains(&Some(authorization)) {
            return Err(Error::Scope);
        }
        self.view(id)?.remove();
        Ok(())
    }
}

impl Binding {
    // Order each native step claim and each positive completion against the
    // original Cell and the whole continuous grant. A step claimed before a
    // close stays covered by the retained access until native withdrawal.
    fn finish_protect(
        self,
        id: ProjectionId,
        mode: TurnMode,
        operation: impl FnOnce(View<'_>, &mut cell::CellTurn<'_>) -> Result<ProjectionProgress, Error>,
    ) -> Result<ProjectionProgress, Error> {
        let admission = self.projection_admission(id)?;
        let completion = self
            .state()
            .acquire(|state| Ok::<_, Error>(state.view(id)?.projection.protect_completion(id)))??;
        let mut workspace = TurnWorkspace::<{ 6 + 2 * MAX_DEPTH }>::new();
        let mut plan = workspace.plan();
        plan.insert(self.state()).expect("original Nest");
        admission.plan(&mut plan)?;
        if let Some((_, receiver)) = completion {
            receiver.plan(&mut plan);
        }
        plan.acquire(mode, |held| {
            let state = held.access(self.state()).expect("original Nest");
            let current = state.view(id)?.projection.protect_completion(id);
            let key = |(ticket, receiver)| (ticket, ptr::from_ref(receiver));
            if current.map(key) != completion.map(key) {
                return Err(Error::Busy);
            }
            let progress =
                admission.with_view(self, super::Backend::InstalledCpu, held, operation)?;
            if progress == ProjectionProgress::Active
                && let Some((ticket, receiver)) = completion
            {
                receiver.complete(held, ticket, ProtectOutcome::Applied(ticket));
            }
            Ok(progress)
        })?
    }

    fn with_projection<R>(
        self,
        id: ProjectionId,
        mode: TurnMode,
        operation: impl FnOnce(View<'_>, &mut cell::CellTurn<'_>) -> Result<R, Error>,
    ) -> Result<R, Error> {
        self.with_projection_gates(id, mode, super::Backend::InstalledCpu, operation)
    }

    pub(super) fn with_projection_gates<R>(
        self,
        id: ProjectionId,
        mode: TurnMode,
        backend: super::Backend,
        operation: impl FnOnce(View<'_>, &mut cell::CellTurn<'_>) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let original = self.projection_admission(id)?;
        let mut workspace = TurnWorkspace::<{ 5 + 2 * MAX_DEPTH }>::new();
        let mut plan = workspace.plan();
        plan.insert(self.state()).expect("original Nest");
        original.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            original.with_view(self, backend, held, operation)
        })?
    }

    pub(in crate::basis::nest) fn projection_admission(
        self,
        id: ProjectionId,
    ) -> Result<ProjectionAdmission, Error> {
        let (slot, grants, recovery) = self.state().acquire(|state| {
            let projection = state.view(id)?.projection;
            let slot = projection.access.slot();
            let grants = if projection.phase == ProjectionPhase::Removing {
                [None, None]
            } else {
                state.projection_grants(id)?
            };
            let placement = state.view(id)?.placement;
            let recovery = match placement {
                super::Placement::Reserved(span) if state.spans.is_recoverable(span)? => {
                    Some(self.nest)
                }
                _ => None,
            };
            Ok::<_, Error>((slot, grants, recovery))
        })??;
        Ok(ProjectionAdmission {
            id,
            slot,
            grants,
            recovery,
        })
    }
}

/// Discover the original physical and grant Turns once; revalidate their
/// authority together with the caller's other admission and hardware state.
#[derive(Clone, Copy)]
pub(in crate::basis::nest) struct ProjectionAdmission {
    id: ProjectionId,
    slot: &'static cell::CellSlot,
    grants: [Option<Registration>; 2],
    recovery: Option<&'static super::super::Nest>,
}

impl ProjectionAdmission {
    pub(in crate::basis::nest) fn plan(
        &self,
        plan: &mut crate::metal::sync::treaty::TurnPlan<'_, '_>,
    ) -> Result<(), Error> {
        if let Some(nest) = self.recovery {
            nest.plan_recovery_view(self.id, plan)?;
        }
        self.slot.plan(plan);
        for grant in self.grants.into_iter().flatten() {
            grant.plan_admission(plan).map_err(Error::Pend)?;
        }
        Ok(())
    }

    pub(in crate::basis::nest) fn device_active(
        &self,
        binding: Binding,
        held: &mut crate::metal::sync::treaty::TurnAccess<'_>,
        source: super::super::RequesterSlotId,
        reservation: Option<super::super::RequesterReservation>,
    ) -> Result<bool, Error> {
        self.with_view(binding, super::Backend::Device, held, |view, _| {
            if !view
                .projection
                .access
                .admits_requester(self.id.context(), source, reservation)
            {
                return Err(Error::Scope);
            }
            Ok(view.projection.phase == ProjectionPhase::Active)
        })
    }

    pub(super) fn with_view<R>(
        &self,
        binding: Binding,
        backend: super::Backend,
        held: &mut crate::metal::sync::treaty::TurnAccess<'_>,
        operation: impl FnOnce(View<'_>, &mut cell::CellTurn<'_>) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let Self {
            id,
            slot,
            grants,
            recovery,
        } = *self;
        let mut grant_open = match recovery {
            Some(_) => binding.check_recovery_view(id, held)?,
            None => true,
        };
        for grant in grants.into_iter().flatten() {
            match grant.check_admission(held) {
                Ok(()) => (),
                Err(crate::basis::pend::Error::Revoked) => grant_open = false,
                Err(error) => return Err(Error::Pend(error)),
            }
        }
        let (state, mut cell) = slot.together(held, binding.state());
        let parent = state.record(binding.id())?;
        // The legacy installed-root constructor permits existing reserved work
        // through Shutting until the owner closes its Span or starts Draining.
        let nest_open = parent.phase == Phase::Open
            || (parent.domain.is_none() && parent.phase == Phase::Shutting);
        let mapping = state.mappings.original(id.mapping())?;
        let (placement, range) = (mapping.placement, mapping.range);
        let placement_open = match placement.check(state, binding.id(), range) {
            Ok(()) => true,
            Err(Error::Shut) => false,
            Err(error) => return Err(error),
        };
        let context_open = backend.context_phase(state, id.context())? == Phase::Open;
        let mut mapping = state.view(id)?;
        if !context_open
            || !grant_open
            || !nest_open
            || !placement_open
            || !mapping
                .projection
                .access
                .admission_open(&cell)
                .map_err(Error::Cell)?
        {
            mapping.remove();
        }
        operation(mapping, &mut cell)
    }
}

pub(in super::super) struct Editor<'a, 'control, 'scope> {
    pub(in super::super) binding: Binding,
    pub(in super::super) root:
        &'a mut crate::metal::memory::mmu::internal::Usage<'control, 'scope, CellPage>,
    pub(in super::super) work: &'a mut super::Work,
}

impl<'control, 'scope> NestWorker<'control, 'scope> {
    pub(in crate::basis::nest) fn projection_editor(&mut self) -> Editor<'_, 'control, 'scope> {
        Editor {
            binding: self.binding,
            root: &mut self.root,
            work: &mut self.work,
        }
    }
}

impl NestWorker<'_, '_> {
    /// Settle an unaccepted native preparation. It never wrote a leaf.
    pub fn cancel_preparation(&mut self, mode: TurnMode) -> Result<(), Error> {
        self.projection_editor().cancel_preparation(mode)
    }
}

impl<W> NestWorker<'_, '_, W> {
    /// Snapshot of the stored revision, accesses and last recorded phase.
    /// An ancestor can already be closed while discovery is pending. Even
    /// Active is only diagnostic: a native step checks the live gates with
    /// the Cell and the original Nest, and a Unit enters via its ExecutionRef.
    pub fn observe_projection(&self, id: ProjectionId) -> Result<ProjectionObservation, Error> {
        self.binding.state().acquire(|state| {
            state.record(self.id())?;
            let view = state.view(id)?;
            Ok(view.projection.observation(view.placement, view.range))
        })?
    }

    /// Return the two-position compatibility snapshot. For larger fanout, use
    /// [Self::next_mapping_projection]. Includes original projection identities still
    /// held by this Mapping, including native effects awaiting withdrawal.
    /// Revalidate each identity before acting on it after this observation.
    pub fn mapping_projections(
        &self,
        id: MappingId,
    ) -> Result<impl Iterator<Item = ProjectionId> + use<W>, Error> {
        let views = self.binding.state().acquire(|state| {
            state.record(self.id())?;
            let mapping = state.mappings.original(id)?;
            if mapping.retained > 2 {
                return Err(Error::Capacity);
            }
            let head = mapping.first_view;
            let next = head
                .map(|id| state.views.original(id).map(|r| r.next))
                .transpose()?
                .flatten();
            Ok::<_, Error>([head, next])
        })??;
        Ok(views.into_iter().flatten())
    }

    /// Return K (projections yet to enter Removing) and R (all unsettled projections)
    /// from one observation of the original address relation.
    pub fn mapping_projection_counts(&self, id: MappingId) -> Result<(usize, usize), Error> {
        self.binding.state().acquire(|state| {
            state.record(self.id())?;
            let mapping = state.mappings.original(id)?;
            Ok((mapping.not_removing, mapping.retained))
        })?
    }

    /// Read one live or withdrawing identity from the original Mapping. Start
    /// with None. If a previously returned position retires, restart at the head.
    pub fn next_mapping_projection(
        &self,
        id: MappingId,
        after: Option<ProjectionId>,
    ) -> Result<Option<ProjectionId>, Error> {
        self.binding.state().acquire(|state| {
            state.record(self.id())?;
            let mapping = state.mappings.original(id)?;
            let Some(cursor) = after else {
                return Ok(mapping.first_view);
            };
            if cursor.mapping() != id {
                return Err(Error::Scope);
            }
            Ok(state.views.original(cursor)?.next)
        })?
    }

    /// Close this exact projection while its committed revision still matches.
    /// An accepted Protect keeps both accesses until native retirement completes.
    pub fn unproject(&mut self, id: ProjectionId, revision: u64) -> Result<(), Error> {
        self.binding.state().acquire(|state| {
            state.record(self.id())?;
            state.close_revision(id, revision)
        })?
    }

    /// Join the address owner with the additional Context's Unproject holding
    /// to close the committed revision. Retirement survives the requester
    /// and keeps both sides of an in-flight protection until native withdrawal.
    pub fn unproject_authorized(
        &mut self,
        id: ProjectionId,
        revision: u64,
        permit: HoldingAccess<ContextPermit>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        if id.mapping().nest() != self.id() {
            return Err(Error::Scope);
        }
        let binding = self.binding;
        let mut space = TurnWorkspace::<{ 1 + HOLDING_TURNS }>::new();
        let mut plan = space.plan();
        plan.insert(binding.state()).expect("original Nest");
        permit.plan(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            if !permit
                .resolve(held)
                .map_err(Error::Pend)?
                .admits_unproject(id.context())
            {
                return Err(Error::Scope);
            }
            let state = held.access(binding.state()).expect("original Nest");
            state.record(binding.id())?;
            state.close_revision(id, revision)
        })?
    }
}

impl NestWorker<'_, '_> {
    /// Select the exact additional projection and current revision to change.
    pub fn prepare_protect(
        &self,
        id: ProjectionId,
        revision: u64,
        rights: Rights,
        permit: HoldingAccess<ContextPermit>,
    ) -> Result<ProtectRequest, Error> {
        if id.mapping().nest() != self.id() {
            return Err(Error::Scope);
        }
        let observed = self.observe_projection(id)?;
        if observed.revision != revision {
            return Err(Error::State);
        }
        Ok(ProtectRequest {
            completion: None,
            id,
            revision,
            rights,
            permit,
        })
    }

    /// Admit one complete change of the exact Active revision. Pure
    /// narrowing reuses its accepted access; widening must provide a new
    /// live preparation for all target rights on the same Cell and range.
    /// Failure preserves both the Active revision and original preparation.
    pub fn begin_protect(
        &mut self,
        id: ProjectionId,
        revision: u64,
        rights: Rights,
        replacement: Option<(&'static AccessPreparation, AccessId)>,
        mode: TurnMode,
    ) -> Result<u64, Error> {
        self.projection_editor()
            .begin_protect::<{ 7 + 2 * MAX_DEPTH }>(
                id,
                revision,
                rights,
                replacement,
                None,
                None,
                mode,
            )
    }

    /// Reserve a durable one-shot result in the same commit as both revisions.
    pub fn begin_protect_observed(
        &mut self,
        id: ProjectionId,
        revision: u64,
        rights: Rights,
        replacement: Option<(&'static AccessPreparation, AccessId)>,
        receiver: &'static ProtectCompletion,
        mode: TurnMode,
    ) -> Result<ProtectId, Error> {
        let revision = self
            .projection_editor()
            .begin_protect::<{ 8 + 2 * MAX_DEPTH }>(
                id,
                revision,
                rights,
                replacement,
                None,
                Some(receiver),
                mode,
            )?;
        Ok(ProtectId {
            projection: id,
            revision,
        })
    }

    /// Accept one discovered use of an exactly closed Cell into the same
    /// monotonic Mapping retirement as Unmap for the sole projection. An in-flight Protect may
    /// have two uses, both of which remain owned until native settlement.
    /// This is a trusted discovery handoff, not ordinary DELETE authority.
    pub fn accept_closed_access(
        &mut self,
        cursor: &mut AccessCursor,
        consumer: AccessConsumer,
        access: AccessId,
        mode: TurnMode,
    ) -> Result<(), Error> {
        if !ProjectionId::accepts_target(self.id(), consumer.0) {
            return Err(Error::Scope);
        }
        let binding = self.binding;
        let slot = cursor.slot();
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state()).expect("original Nest");
        slot.plan(&mut plan);
        plan.acquire(mode, |held| {
            let (state, mut cell) = slot.together(held, binding.state());
            state.record(binding.id())?;
            if cursor
                .check_consumer(&mut cell, consumer, access)
                .map_err(Error::Cell)?
            {
                // A live original AccessRecord with no matching Mapping
                // is an invariant failure, not a Gone completion receipt.
                let projection = state
                    .projection_target(binding.id(), consumer.0)
                    .ok_or(Error::Scope)?;
                let mut original = state.view(projection).map_err(|_| Error::State)?;
                let owns = |original: &AcceptedAccess| {
                    original.id() == access && ptr::eq(original.slot(), slot)
                };
                if !owns(&original.projection.access)
                    && !original
                        .projection
                        .target
                        .as_ref()
                        .and_then(|target| target.replacement.as_ref())
                        .is_some_and(owns)
                {
                    return Err(Error::State);
                }
                original.remove();
            }
            // The exact owner has accepted retirement or the original
            // record has gone. Only now may the discovery pass advance.
            cursor.acknowledge(&mut cell, access);
            Ok(())
        })?
    }

    /// Drive the actual native effect outside Nest/Cell Turns, then settle
    /// its original Mapping. A Busy acknowledgement retains the work.
    ///
    /// # Safety
    /// All independent users of a removing or protecting mapping have
    /// stopped and cannot reenter the old revision. Retain the original
    /// local root, backing RAM and native control scope.
    pub unsafe fn advance_projection(
        &mut self,
        id: ProjectionId,
        mode: TurnMode,
    ) -> Result<ProjectionProgress, Error> {
        unsafe { self.projection_editor().advance_projection(id, mode) }
    }
}

impl Editor<'_, '_, '_> {
    pub(in super::super) fn cancel_preparation(&mut self, mode: TurnMode) -> Result<(), Error> {
        if let Some(translation) = self.work.prepared.as_mut() {
            assert!(matches!(
                translation.phase(),
                TranslationPhase::Prepared | TranslationPhase::Removing
            ));
            // At most four original, never-written leaves. A failed step
            // retains the exact remaining claims for a later cancellation.
            while translation.phase() != TranslationPhase::Removed {
                unsafe { self.root.remove_translation(translation, mode) }.map_err(Error::from)?;
            }
            self.work.prepared = None;
        }
        Ok(())
    }
    pub(in super::super) fn protect_selected(
        &mut self,
        request: ProtectRequest,
        replacement: Option<(&'static AccessPreparation, AccessId)>,
        mode: TurnMode,
    ) -> Result<u64, Error> {
        self.begin_protect::<{ 8 + 2 * MAX_DEPTH + HOLDING_TURNS }>(
            request.id,
            request.revision,
            request.rights,
            replacement,
            Some(request.permit),
            request.completion,
            mode,
        )
    }

    fn begin_protect<const TURNS: usize>(
        &mut self,
        id: ProjectionId,
        revision: u64,
        rights: Rights,
        replacement: Option<(&'static AccessPreparation, AccessId)>,
        operation: Option<HoldingAccess<ContextPermit>>,
        completion: Option<&'static ProtectCompletion>,
        mode: TurnMode,
    ) -> Result<u64, Error> {
        if id.context() != self.binding.context() {
            return Err(Error::Scope);
        }

        if self.work.prepared.is_some()
            || self.work.active.is_some()
            || self.root.has_pending_edit()
        {
            return Err(Error::Busy);
        }
        if self.root.installed().is_none() {
            return Err(Error::Scope);
        }
        let binding = self.binding;
        let (slot, grants, recovery) = binding.state().acquire(|state| {
            state.record(binding.id())?;
            let slot = state.view(id)?.projection.access.slot();
            let placement = state.view(id)?.placement;
            Ok::<_, Error>((
                slot,
                state.projection_grants(id)?,
                state.placement_source(placement)?,
            ))
        })??;
        let input = replacement
            .map(|(receiver, id)| cpu_projection_input(receiver, id).map(|(input, _)| input))
            .transpose()
            .map_err(Error::Cell)?;
        if input
            .as_ref()
            .is_some_and(|input| !ptr::eq(input.slot(), slot) || input.rights() != rights)
        {
            return Err(Error::Scope);
        }
        let mut workspace = TurnWorkspace::<TURNS>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state()).expect("original Nest");
        slot.plan(&mut plan);
        if let Some(r) = recovery {
            r.source.plan(&mut plan).map_err(Error::Flat)?;
        }
        if let Some(receiver) = completion {
            receiver.plan(&mut plan);
        }
        if let Some(input) = input.as_ref() {
            input.plan(&mut plan);
        }
        for authorization in grants.into_iter().flatten() {
            authorization
                .plan_admission(&mut plan)
                .map_err(Error::Pend)?;
        }
        if let Some(permit) = operation {
            permit.plan(&mut plan).map_err(Error::Pend)?;
        }
        plan.acquire(mode, |held| {
            if let Some(permit) = operation
                && !permit
                    .resolve(held)
                    .map_err(Error::Pend)?
                    .admits_protect(id.context())
            {
                return Err(Error::Scope);
            }
            if let Some(r) = recovery {
                if !binding.recovery_content(id.mapping(), r.source, held)? {
                    return Err(Error::Shut);
                }
                if !r.ceiling.covers(rights) {
                    return Err(Error::Scope);
                }
            }
            for authorization in grants.into_iter().flatten() {
                authorization.check_admission(held).map_err(Error::Pend)?;
            }
            if let Some(receiver) = completion {
                receiver.require_empty(held)?;
            }
            let (next, protection) = {
                let (state, mut cell) = slot.together(held, binding.state());
                let parent = state.record(binding.id())?.phase;
                if operation.is_some() {
                    let (phase, native) = state.active_context(id.context())?;
                    if parent != Phase::Open || phase != Phase::Open {
                        return Err(Error::Shut);
                    }
                    if !native.is_current() {
                        return Err(Error::Scope);
                    }
                } else if parent == Phase::Draining
                    || state.context_phase(id.context())? != Phase::Open
                {
                    return Err(Error::Shut);
                }
                let original = state.view(id)?;
                if !original
                    .projection
                    .access
                    .admission_open(&cell)
                    .map_err(Error::Cell)?
                {
                    return Err(Error::Cell(cell::Error::Shut));
                }
                let (placement, range) = (original.placement, original.range);
                if input.is_some() {
                    state.allows_new_effect(range)?;
                }
                placement.check(state, binding.id(), range)?;
                let original = state.view(id)?;
                if original.projection.phase != ProjectionPhase::Active {
                    return Err(Error::Busy);
                }
                if original.projection.revision != revision || original.projection.target.is_some()
                {
                    return Err(Error::State);
                }
                let leaf = match (original.projection.rights, rights, input.is_some()) {
                    (Rights::READ_WRITE | Rights::READ_EXECUTE, Rights::READ, false) => {
                        LeafAccess::ReadOnly
                    }
                    (Rights::READ, Rights::READ_WRITE, true) => LeafAccess::ReadWrite,
                    (Rights::READ, Rights::READ_EXECUTE, true) => LeafAccess::ReadExecute,
                    _ => return Err(Error::Scope),
                };
                let next = revision.checked_add(1).ok_or(Error::Exhausted)?;
                let translation = original
                    .projection
                    .translation
                    .as_ref()
                    .ok_or(Error::State)?;
                if NestRange::from(translation.range()) != range {
                    return Err(Error::Scope);
                }
                if self::rights(translation.access()) != original.projection.rights {
                    return Err(Error::Cell(cell::Error::Access));
                }
                original
                    .projection
                    .access
                    .check_protection(
                        &mut cell,
                        id.consumer(),
                        translation.physical(),
                        original.projection.rights,
                        input.as_ref(),
                    )
                    .map_err(Error::Cell)?;
                let protection = translation.prepare_protection(leaf).map_err(Error::Table)?;
                (next, protection)
            };
            // Every logical and native capacity check has succeeded. The
            // new access's final joint admission is the first possible
            // commit write; nothing fallible follows.
            let replacement = input
                .as_ref()
                .map(|input| {
                    let audience = held
                        .access(binding.state())
                        .expect("original Nest")
                        .cpu_audience(id.context(), input.audience)?;
                    input
                        .accept(held, id.consumer(), audience)
                        .map_err(Error::Cell)
                })
                .transpose()?;
            if let Some(receiver) = completion {
                receiver
                    .attach(
                        held,
                        ProtectId {
                            projection: id,
                            revision: next,
                        },
                        (),
                    )
                    .expect("preflighted operation result");
            }
            let state = held.access(binding.state()).expect("original Nest");
            let original = state.view(id).expect("validated Mapping");
            original
                .projection
                .translation
                .as_mut()
                .expect("original Translation")
                .begin_protection(protection);
            original.projection.target = Some(Protection {
                completion,
                revision: next,
                rights,
                replacement,
            });
            original.projection.phase = ProjectionPhase::Protecting;
            Ok(next)
        })?
    }
    pub(in super::super) unsafe fn advance_projection(
        &mut self,
        id: ProjectionId,
        mode: TurnMode,
    ) -> Result<ProjectionProgress, Error> {
        if id.context() != self.binding.context() {
            return Err(Error::Scope);
        }

        if self.root.has_pending_edit() {
            return Err(Error::Busy);
        }
        let binding = self.binding;
        if self.work.active.as_ref().is_some_and(|work| work.id != id) {
            return Err(Error::Busy);
        }
        let phase = binding.with_projection(id, mode, |mut original, _| {
            if self
                .work
                .active
                .as_ref()
                .is_some_and(|work| work.failed_install)
            {
                original.remove();
            }
            if original.projection.phase == ProjectionPhase::Active {
                let effect = original
                    .projection
                    .translation
                    .as_ref()
                    .ok_or(Error::State)?;
                if effect.phase() != TranslationPhase::Active
                    || NestRange::from(effect.range()) != original.range
                    || rights(effect.access()) != original.projection.rights
                {
                    return Err(Error::State);
                }
                if self.root.installed().is_none() {
                    return Err(Error::Scope);
                }
                return Ok(ProjectionPhase::Active);
            }
            if self.work.active.is_none() {
                self.work.active = Some(ActiveWork {
                    id,
                    translation: original
                        .projection
                        .translation
                        .take()
                        .expect("original Translation"),
                    failed_install: false,
                });
            }
            Ok(original.projection.phase)
        })?;
        if phase == ProjectionPhase::Active {
            return Ok(ProjectionProgress::Active);
        }
        let work = self.work.active.as_mut().expect("original native work");
        if phase == ProjectionPhase::Installing {
            if let Err(error) =
                unsafe { self.root.install_translation(&mut work.translation, mode) }
            {
                let error = Error::from(error);
                if error != Error::Table(TableError::Acquire(TurnAcquireError::Busy)) {
                    work.failed_install = true;
                }
                return Err(error);
            }
            if work.translation.phase() != TranslationPhase::Active {
                return Ok(ProjectionProgress::Pending);
            }
            return binding.with_projection(id, mode, |original, _| {
                let work = self.work.active.take().expect("installed original work");
                original.projection.translation = Some(work.translation);
                if original.projection.phase == ProjectionPhase::Installing {
                    original.projection.phase = ProjectionPhase::Active;
                    Ok(ProjectionProgress::Active)
                } else {
                    Ok(ProjectionProgress::Pending)
                }
            });
        }

        if phase == ProjectionPhase::Protecting {
            if let Err(error) = unsafe { self.root.advance_protection(&mut work.translation, mode) }
            {
                let error = Error::from(error);
                if error != Error::Table(TableError::Acquire(TurnAcquireError::Busy)) {
                    work.failed_install = true;
                }
                return Err(error);
            }
            if work.translation.phase() != TranslationPhase::Active {
                return Ok(ProjectionProgress::Pending);
            }
            return binding.finish_protect(id, mode, |original, cell| {
                if original.projection.phase != ProjectionPhase::Protecting {
                    return Ok(ProjectionProgress::Pending);
                }
                let target = original.projection.target.as_ref().ok_or(Error::State)?;
                let work = self.work.active.as_ref().expect("original protection");
                if original.range != work.translation.range().into()
                    || original.projection.revision.checked_add(1) != Some(target.revision)
                {
                    return Err(Error::State);
                }
                let translation = &work.translation;
                if translation.phase() != TranslationPhase::Active
                    || rights(translation.access()) != target.rights
                {
                    return Err(Error::Cell(cell::Error::Access));
                }
                match (target.rights, target.replacement.as_ref()) {
                    (Rights::READ, None) => original
                        .projection
                        .access
                        .narrow(cell, id.consumer(), translation.physical())
                        .map_err(Error::Cell)?,
                    (Rights::READ_WRITE | Rights::READ_EXECUTE, Some(replacement)) => original
                        .projection
                        .access
                        .settle_replaced(cell, id.consumer(), replacement, translation.physical())
                        .map_err(Error::Cell)?,
                    _ => return Err(Error::State),
                }
                let target = original.projection.target.take().expect("settled target");
                if let Some(replacement) = target.replacement {
                    original.projection.access = replacement;
                }
                let work = self
                    .work
                    .active
                    .take()
                    .expect("completed original protection");
                original.projection.translation = Some(work.translation);
                original.projection.revision = target.revision;
                original.projection.rights = target.rights;
                original.projection.phase = ProjectionPhase::Active;
                Ok(ProjectionProgress::Active)
            });
        }

        unsafe { self.root.remove_translation(&mut work.translation, mode) }
            .map_err(Error::from)?;
        if work.translation.phase() != TranslationPhase::Removed {
            return Ok(ProjectionProgress::Pending);
        }
        self.settle_projection(id, mode)
    }
}

/// The fixed supervisor profile joins all reachable views on Unit publication.
/// Discovery releases the Nest between directory slots. Publication checks the
/// count and every original identity, including any in-flight or closing view.
pub(crate) const UNIT_VIEW_LIMIT: usize = 3;
pub(crate) struct UnitViews([Option<ProjectionAdmission>; UNIT_VIEW_LIMIT]);

impl Binding {
    pub(crate) fn unit_views(self) -> Result<UnitViews, Error> {
        let (count, mut next) = self.state().acquire(|state| {
            Ok::<_, Error>((
                *state.view_count(self.context())?,
                state.context_projection(self.context())?,
            ))
        })??;
        if count > UNIT_VIEW_LIMIT {
            return Err(Error::Capacity);
        }
        let mut views = UnitViews([None; UNIT_VIEW_LIMIT]);
        for entry in &mut views.0 {
            let Some(id) = next else {
                break;
            };
            *entry = Some(self.projection_admission(id)?);
            next = self
                .state()
                .acquire(|state| state.next_context_view(id))??;
        }
        if next.is_some() {
            return Err(Error::Capacity);
        }
        Ok(views)
    }
}

impl UnitViews {
    pub(crate) fn plan(
        &self,
        plan: &mut crate::metal::sync::treaty::TurnPlan<'_, '_>,
    ) -> Result<(), Error> {
        for view in self.0.iter().flatten() {
            view.plan(plan)?;
        }
        Ok(())
    }
    pub(crate) fn validate(
        &self,
        binding: Binding,
        held: &mut crate::metal::sync::treaty::TurnAccess<'_>,
        unit: crate::basis::unit::UnitId,
    ) -> Result<(), Error> {
        let state = held.access(binding.state()).expect("original Nest");
        if *state.view_count(binding.context())? != self.0.iter().flatten().count() {
            return Err(Error::Busy);
        }
        for view in self.0.iter().flatten() {
            view.with_view(binding, super::Backend::InstalledCpu, held, |record, _| {
                if record.projection.phase != ProjectionPhase::Active {
                    return Err(Error::Shut);
                }
                if !record
                    .projection
                    .access
                    .admits_unit(binding.context(), unit)
                {
                    return Err(Error::Scope);
                }
                Ok(())
            })?;
        }
        Ok(())
    }
}

impl State {
    pub(in super::super) fn projection_retained(
        &mut self,
        id: ProjectionId,
    ) -> Result<bool, Error> {
        match self.view(id) {
            Ok(_) => Ok(true),
            Err(Error::Gone) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// All current leaves at this address must be stable before we promise
    /// that no later installation or expansion can bypass the exclusion.
    pub(in super::super) fn exclusion_range(
        &mut self,
        id: ProjectionId,
        source: super::super::RequesterSlotId,
        reservation: Option<super::super::RequesterReservation>,
    ) -> Result<NestRange, Error> {
        let original = self.view(id)?;
        let range = original.range;
        if !original
            .projection
            .access
            .admits_requester(id.context(), source, reservation)
        {
            return Err(Error::Scope);
        }
        let mapping = self.mappings.original(id.mapping())?;
        if !mapping.admits_project() {
            return Err(Error::Shut);
        }
        let mut next = mapping.first_view;
        while let Some(id) = next {
            let view = self.views.original(id)?;
            if view.projection.phase != ProjectionPhase::Active {
                return Err(Error::Busy);
            }
            next = view.next;
        }
        Ok(range)
    }
}
