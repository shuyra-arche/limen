//! Independent Mapping–Context projections, access changes and native withdrawal.

mod protection;
use super::super::{
    ContextId, ContextRef, CpuWorker, Error, NestId, NestLocator, NestWorker, Phase, Qualification,
};
use super::super::{ContextPermit, ProtectCompletion, ProtectId, ProtectOutcome, State};
use super::{EffectTicket, MappingId, Placement};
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
        identity::treaty::{Key, Slot},
        memory::mmu::{
            internal::{PAGE_BYTES, Translation, TranslationPhase},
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

/// An independently checked original requester scope for native mapping providers.
#[derive(Clone, Copy)]
pub(crate) struct RequesterAudience(cell::Audience);

impl RequesterAudience {
    pub(crate) fn qualified(context: ContextId, scope: super::super::QualificationId) -> Self {
        Self(cell::Audience::qualified_sources(context, scope))
    }

    pub(crate) fn slot(context: ContextId, slot: super::super::RequesterSlotId) -> Self {
        Self(cell::Audience::selected_source(context, slot))
    }

    pub(crate) fn association(original: super::super::AssociationId) -> Self {
        Self(cell::Audience::reserved_source(original))
    }
}

enum Stage {
    Installing,
    Active,
    Protecting(Protection),
    Removing(Option<Protection>),
}

pub(crate) struct Projection {
    pub(super) rights: Rights,
    pub(super) access: AcceptedAccess,
    pub(super) revision: u64,
    stage: Stage,
    pub(super) retirement: Option<&'static super::ProjectionRetirement>,
    pub(super) authorization: Option<Registration>,
    // The owning Context supplies the custody position and the Projection supplies the generation.
    effect: Option<Slot>,
}

impl Projection {
    fn installing(
        rights: Rights,
        access: AcceptedAccess,
        authorization: Option<Registration>,
        effect: Option<Slot>,
    ) -> Self {
        Self {
            rights,
            access,
            authorization,
            effect,
            revision: 1,
            stage: Stage::Installing,
            retirement: None,
        }
    }

    pub(crate) fn adopt_requester(
        input: &PreparedAccess,
        id: ProjectionId,
        audience: RequesterAudience,
        permit: HoldingAccess<ContextPermit>,
        span: Option<Registration>,
        effect: Option<Slot>,
        held: &mut crate::metal::sync::treaty::TurnAccess<'_>,
    ) -> Result<(Self, Option<Registration>), Error> {
        Self::adopt(input, id, audience.0, Some(permit), span, effect, held)
    }

    pub(super) fn adopt(
        input: &PreparedAccess,
        id: ProjectionId,
        audience: cell::Audience,
        permit: Option<HoldingAccess<ContextPermit>>,
        span: Option<Registration>,
        effect: Option<Slot>,
        held: &mut crate::metal::sync::treaty::TurnAccess<'_>,
    ) -> Result<(Self, Option<Registration>), Error> {
        let span = span
            .map(|original| original.prepare_use(held, id.target()))
            .transpose()
            .map_err(Error::Pend)?;
        let context = permit
            .map(|original| original.prepare_use(held, id.target()))
            .transpose()
            .map_err(Error::Pend)?;
        let access = input
            .accept(held, id.consumer(), audience)
            .map_err(Error::Cell)?;
        let span = span.map(|prepared| prepared.publish(held));
        let context = context.map(|prepared| prepared.publish(held));
        let (grant, span) = match context {
            Some(context) => (Some(context), span),
            None => (span, None),
        };
        Ok((
            Self::installing(input.rights(), access, grant, effect),
            span,
        ))
    }

    pub(crate) fn phase(&self) -> ProjectionPhase {
        match self.stage {
            Stage::Installing => ProjectionPhase::Installing,
            Stage::Active => ProjectionPhase::Active,
            Stage::Protecting(_) => ProjectionPhase::Protecting,
            Stage::Removing(_) => ProjectionPhase::Removing,
        }
    }

    pub(crate) fn activate(&mut self) {
        assert!(matches!(self.stage, Stage::Installing));
        self.stage = Stage::Active;
    }

    fn target(&self) -> Option<&Protection> {
        match &self.stage {
            Stage::Protecting(target) | Stage::Removing(Some(target)) => Some(target),
            _ => None,
        }
    }

    fn begin_protection(&mut self, target: Protection) {
        assert!(matches!(self.stage, Stage::Active));
        self.stage = Stage::Protecting(target);
    }

    fn complete_protection(&mut self) -> Protection {
        let Stage::Protecting(target) = core::mem::replace(&mut self.stage, Stage::Active) else {
            unreachable!("preflighted protection")
        };
        target
    }

    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    pub(crate) fn rights(&self) -> Rights {
        self.rights
    }

    pub(crate) fn effect_slot(&self) -> Option<Slot> {
        self.effect
    }

    pub(super) fn ticket(&self, projection: ProjectionId) -> Result<EffectTicket, Error> {
        let slot = self.effect.ok_or(Error::Scope)?;
        Ok(EffectTicket { slot, projection })
    }

    pub(super) fn protect_completion(
        &self,
        id: ProjectionId,
    ) -> Option<(ProtectId, &'static ProtectCompletion)> {
        let target = self.target()?;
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
        translation: &Translation<CellPage>,
    ) -> Result<(), Error> {
        let replacement = self.target().and_then(|target| target.replacement.as_ref());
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

pub(crate) struct View<'a> {
    not_removing: &'a mut usize,
    pub(super) placement: Placement,
    pub(super) range: NestRange,
    pub(crate) projection: &'a mut Projection,
}

impl View<'_> {
    pub(super) fn remove(&mut self) {
        if self.projection.phase() != ProjectionPhase::Removing {
            let stage = core::mem::replace(&mut self.projection.stage, Stage::Removing(None));
            if let Stage::Protecting(target) = stage {
                self.projection.stage = Stage::Removing(Some(target));
            }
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
            target: self.target().map(|target| (target.revision, target.rights)),
            target_access: self
                .target()
                .and_then(|target| target.replacement.as_ref().map(AcceptedAccess::id)),
            phase: self.phase(),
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
            let view = self.projection_index.original(id)?;
            if view.projection.phase() != ProjectionPhase::Active
                || !self.mappings.original(id.mapping())?.admits_project()
            {
                return Err(Error::Busy);
            }
            cursor = self.next_context_projection_link(id)?;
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

    pub(crate) fn projection_requester(
        &mut self,
        id: ProjectionId,
    ) -> Result<super::super::RequesterSlotId, Error> {
        self.view(id)?
            .projection
            .access
            .requester(id.context())
            .ok_or(Error::Gone)
    }

    pub(super) fn view(&mut self, id: ProjectionId) -> Result<View<'_>, Error> {
        let mapping = self.mappings.original(id.mapping())?;
        let (placement, range) = (mapping.placement, mapping.range);
        let projection = &mut self.projection_index.original_mut(id)?.projection;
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

impl NestLocator {
    pub(crate) fn require_processor(
        self,
        held: &mut crate::metal::sync::treaty::TurnAccess<'_>,
        context: ContextId,
    ) -> Result<(), Error> {
        held.access(self.state())
            .expect("original Nest")
            .active_context(context)?;
        Ok(())
    }

    // Order each native step claim and each positive completion against the
    // original Cell and the whole continuous grant. A step claimed before a
    // close stays covered by the retained access until native withdrawal.
    fn finish_protect(
        self,
        id: ProjectionId,
        qualification: &'static Qualification,
        mode: TurnMode,
        operation: impl FnOnce(View<'_>, &mut cell::CellTurn<'_>) -> Result<ProjectionProgress, Error>,
    ) -> Result<ProjectionProgress, Error> {
        let admission = self.projection_admission(id)?;
        let completion = self
            .state()
            .acquire(|state| Ok::<_, Error>(state.view(id)?.projection.protect_completion(id)))??;
        let mut workspace = TurnWorkspace::<{ 7 + 2 * MAX_DEPTH }>::new();
        let mut plan = workspace.plan();
        plan.insert(self.state()).expect("original Nest");
        qualification.plan(&mut plan)?;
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
            self.require_processor(held, id.context())?;
            let progress = admission.with_view(self, held, qualification, operation)?;
            if progress == ProjectionProgress::Active
                && let Some((ticket, receiver)) = completion
            {
                receiver.complete(held, ticket, ProtectOutcome::Applied(ticket));
            }
            Ok(progress)
        })?
    }

    pub(crate) fn with_projection_gates<R>(
        self,
        id: ProjectionId,
        qualification: &'static Qualification,
        mode: TurnMode,
        operation: impl FnOnce(View<'_>, &mut cell::CellTurn<'_>) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let original = self.projection_admission(id)?;
        let mut workspace = TurnWorkspace::<{ 6 + 2 * MAX_DEPTH }>::new();
        let mut plan = workspace.plan();
        plan.insert(self.state()).expect("original Nest");
        qualification.plan(&mut plan)?;
        original.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            original.with_view(self, held, qualification, operation)
        })?
    }

    pub(crate) fn projection_admission(
        self,
        id: ProjectionId,
    ) -> Result<ProjectionAdmission, Error> {
        let (slot, grants, recovery, revision, access, phase) =
            self.state().acquire(|state| {
                let projection = state.view(id)?.projection;
                let slot = projection.access.slot();
                let revision = projection.revision;
                let access = projection.access.id();
                let phase = projection.phase();
                let grants = if phase == ProjectionPhase::Removing {
                    [None, None]
                } else {
                    state.projection_grants(id)?
                };
                let placement = state.view(id)?.placement;
                let recovery = match placement {
                    super::Placement::Reserved(span) if state.spans.is_recoverable(span)? => {
                        Some(self.slot)
                    }
                    _ => None,
                };
                Ok::<_, Error>((slot, grants, recovery, revision, access, phase))
            })??;
        Ok(ProjectionAdmission {
            id,
            slot,
            grants,
            recovery,
            revision,
            access,
            phase,
        })
    }
}

/// Discover the original physical and grant Turns once; revalidate their
/// authority together with the caller's other admission and hardware state.
#[derive(Clone, Copy)]
pub(crate) struct ProjectionAdmission {
    id: ProjectionId,
    slot: &'static cell::CellSlot,
    grants: [Option<Registration>; 2],
    recovery: Option<&'static super::super::Nest>,
    revision: u64,
    access: AccessId,
    phase: ProjectionPhase,
}

impl ProjectionAdmission {
    pub(crate) fn plan(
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
        binding: NestLocator,
        held: &mut crate::metal::sync::treaty::TurnAccess<'_>,
        qualification: &'static Qualification,
        source: super::super::RequesterSlotId,
        reservation: Option<super::super::AssociationId>,
    ) -> Result<bool, Error> {
        self.with_view(binding, held, qualification, |view, _| {
            if !view
                .projection
                .access
                .admits_requester(self.id.context(), source, reservation)
            {
                return Err(Error::Scope);
            }
            Ok(view.projection.phase() == ProjectionPhase::Active)
        })
    }

    pub(crate) fn with_view<R>(
        &self,
        binding: NestLocator,
        held: &mut crate::metal::sync::treaty::TurnAccess<'_>,
        qualification: &'static Qualification,
        operation: impl FnOnce(View<'_>, &mut cell::CellTurn<'_>) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let Self {
            id,
            slot,
            grants,
            recovery,
            ..
        } = *self;
        // The actual owner supplies the original permanent scope and has
        // planned its Turn. A closed scope stops new effects, not settlement.
        let scope_open = qualification.is_open(held);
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
        let context_open = state.context_phase(id.context())? == Phase::Open;
        let mut mapping = state.view(id)?;
        let matches_scope =
            |access: &AcceptedAccess| access.matches_scope(id.context(), qualification.id());
        if !matches_scope(&mapping.projection.access)
            || mapping
                .projection
                .target()
                .and_then(|target| target.replacement.as_ref())
                .is_some_and(|access| !matches_scope(access))
        {
            return Err(Error::Scope);
        }
        if !scope_open
            || !context_open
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

pub(crate) struct Editor<'a, 'control, 'scope> {
    pub(in super::super) binding: ContextRef,
    pub(in super::super) root:
        &'a mut crate::metal::memory::mmu::internal::Usage<'control, 'scope, CellPage>,
    pub(in super::super) work: &'a mut super::Work,
}

impl<'a, 'control, 'scope> Editor<'a, 'control, 'scope> {
    pub(crate) fn processor(
        binding: ContextRef,
        root: &'a mut crate::metal::memory::mmu::internal::Usage<'control, 'scope, CellPage>,
        work: &'a mut super::Work,
    ) -> Self {
        Self {
            binding,
            root,
            work,
        }
    }

    pub(crate) fn has_preparation(&self) -> bool {
        self.work.prepared.is_some()
    }

    pub(crate) fn editing_projection(&self) -> Option<ProjectionId> {
        self.work.active.as_ref().map(|work| work.id())
    }

    #[cfg(target_arch = "riscv64")]
    pub(crate) fn with_fault_usage<R>(
        &self,
        query: impl FnOnce(
            ContextRef,
            &crate::metal::memory::mmu::internal::Usage<'_, '_, CellPage>,
        ) -> R,
    ) -> R {
        query(self.binding, self.root)
    }
}

impl<'control, 'scope> CpuWorker<'control, 'scope> {
    pub(in crate::basis::nest) fn projection_editor(&mut self) -> Editor<'_, 'control, 'scope> {
        Editor {
            binding: self.binding(),
            root: &mut self.native.payload.root,
            work: &mut self.native.payload.work,
        }
    }
}

impl CpuWorker<'_, '_> {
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
        self.locator.state().acquire(|state| {
            state.record(self.id())?;
            let view = state.view(id)?;
            Ok(view.projection.observation(view.placement, view.range))
        })?
    }

    /// Return K (projections yet to enter Removing) and R (all unsettled projections)
    /// from one observation of the original address relation.
    pub fn mapping_projection_counts(&self, id: MappingId) -> Result<(usize, usize), Error> {
        self.locator.state().acquire(|state| {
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
        self.locator.state().acquire(|state| {
            state.record(self.id())?;
            let mapping = state.mappings.original(id)?;
            let Some(cursor) = after else {
                return Ok(mapping.projection_head);
            };
            if cursor.mapping() != id {
                return Err(Error::Scope);
            }
            Ok(state.projection_index.original(cursor)?.next)
        })?
    }

    /// Close this exact projection while its committed revision still matches.
    /// An accepted Protect keeps both accesses until native retirement completes.
    pub fn unproject(&mut self, id: ProjectionId, revision: u64) -> Result<(), Error> {
        self.locator.state().acquire(|state| {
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
        let binding = self.locator;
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

impl CpuWorker<'_, '_> {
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
        let binding = self.locator;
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
                        .target()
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
    pub(crate) fn cancel_preparation(&mut self, mode: TurnMode) -> Result<(), Error> {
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
    pub(crate) unsafe fn advance_projection(
        &mut self,
        id: ProjectionId,
        mode: TurnMode,
    ) -> Result<ProjectionProgress, Error> {
        if id.context() != self.binding.context() || self.root.installed().is_none() {
            return Err(Error::Scope);
        }

        if self.root.has_pending_edit() {
            return Err(Error::Busy);
        }
        let binding = self.binding;
        if self
            .work
            .active
            .as_ref()
            .is_some_and(|work| work.id() != id)
        {
            return Err(Error::Busy);
        }
        let qualification = binding.qualification()?;
        let nest = binding.nest;
        let phase = nest.with_projection_gates(id, qualification, mode, |mut original, _| {
            if self
                .work
                .active
                .as_ref()
                .is_some_and(|work| work.failed_install)
            {
                original.remove();
            }
            if original.projection.phase() == ProjectionPhase::Active {
                let effect = self.work.effect(original.projection.ticket(id)?)?;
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
            self.work.lease(original.projection.ticket(id)?)?;
            Ok(original.projection.phase())
        })?;
        if phase == ProjectionPhase::Active {
            return Ok(ProjectionProgress::Active);
        }
        let ticket = self
            .work
            .active
            .as_ref()
            .expect("original native work")
            .ticket;
        let translation = self.work.editing_mut(ticket);
        if phase == ProjectionPhase::Installing {
            if let Err(error) = unsafe { self.root.install_translation(translation, mode) } {
                let error = Error::from(error);
                if error != Error::Table(TableError::Acquire(TurnAcquireError::Busy)) {
                    self.work
                        .active
                        .as_mut()
                        .expect("original native work")
                        .failed_install = true;
                }
                return Err(error);
            }
            if translation.phase() != TranslationPhase::Active {
                return Ok(ProjectionProgress::Pending);
            }
            return nest.with_projection_gates(id, qualification, mode, |original, _| {
                if original.projection.ticket(id)?
                    != self
                        .work
                        .active
                        .as_ref()
                        .expect("original installation")
                        .ticket
                {
                    return Err(Error::State);
                }
                if original.projection.phase() == ProjectionPhase::Installing {
                    self.work.finish(true);
                    original.projection.activate();
                    Ok(ProjectionProgress::Active)
                } else {
                    Ok(ProjectionProgress::Pending)
                }
            });
        }

        if phase == ProjectionPhase::Protecting {
            if let Err(error) = unsafe { self.root.advance_protection(translation, mode) } {
                let error = Error::from(error);
                if error != Error::Table(TableError::Acquire(TurnAcquireError::Busy)) {
                    self.work
                        .active
                        .as_mut()
                        .expect("original native work")
                        .failed_install = true;
                }
                return Err(error);
            }
            if translation.phase() != TranslationPhase::Active {
                return Ok(ProjectionProgress::Pending);
            }
            return nest.finish_protect(id, qualification, mode, |original, cell| {
                if original.projection.phase() != ProjectionPhase::Protecting {
                    return Ok(ProjectionProgress::Pending);
                }
                let target = original.projection.target().ok_or(Error::State)?;
                let translation = self.work.editing(ticket);
                if original.projection.ticket(id)? != ticket
                    || original.range != translation.range().into()
                    || original.projection.revision.checked_add(1) != Some(target.revision)
                {
                    return Err(Error::State);
                }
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
                let target = original.projection.complete_protection();
                if let Some(replacement) = target.replacement {
                    original.projection.access = replacement;
                }
                self.work.finish(true);
                original.projection.revision = target.revision;
                original.projection.rights = target.rights;
                Ok(ProjectionProgress::Active)
            });
        }

        unsafe { self.root.remove_translation(translation, mode) }.map_err(Error::from)?;
        if translation.phase() != TranslationPhase::Removed {
            return Ok(ProjectionProgress::Pending);
        }
        self.settle_projection(id, mode)
    }
}

/// Unit publication uses the current three-view supervisor profile.
/// Other source admissions supply their actual prepaid projection bound.
pub(crate) const UNIT_VIEW_LIMIT: usize = 3;

/// Bounded discovery, not an authority or a second projection directory.
pub(crate) struct ContextViews<const N: usize> {
    projections: [Option<ProjectionAdmission>; N],
    qualification: &'static Qualification,
}

impl ContextRef {
    pub(crate) fn unit_views(self) -> Result<ContextViews<UNIT_VIEW_LIMIT>, Error> {
        self.context_views(self.qualification()?)
    }

    pub(in crate::basis::nest) fn context_views<const N: usize>(
        self,
        qualification: &'static Qualification,
    ) -> Result<ContextViews<N>, Error> {
        let (count, mut next) = self.state().acquire(|state| {
            Ok::<_, Error>((
                *state.projection_count(self.context())?,
                state.context_projection(self.context())?,
            ))
        })??;
        if count > N {
            return Err(Error::Capacity);
        }
        let mut views = ContextViews {
            projections: [None; N],
            qualification,
        };
        for entry in &mut views.projections {
            let Some(id) = next else {
                break;
            };
            *entry = Some(self.nest.projection_admission(id)?);
            next = self
                .state()
                .acquire(|state| state.next_context_projection_link(id))??;
        }
        if next.is_some() {
            return Err(Error::Capacity);
        }
        if views.projections.iter().flatten().count() != count {
            return Err(Error::Busy);
        }
        Ok(views)
    }
}

impl<const N: usize> ContextViews<N> {
    pub(crate) fn plan(
        &self,
        plan: &mut crate::metal::sync::treaty::TurnPlan<'_, '_>,
    ) -> Result<(), Error> {
        self.qualification.plan(plan)?;
        for view in self.projections.iter().flatten() {
            view.plan(plan)?;
        }
        Ok(())
    }

    fn check_set(&self, binding: ContextRef, state: &mut State) -> Result<(), Error> {
        if *state.projection_count(binding.context())? != self.projections.iter().flatten().count()
        {
            return Err(Error::Busy);
        }
        let mut next = state.context_projection(binding.context())?;
        for candidate in self.projections.iter().flatten() {
            if next != Some(candidate.id) {
                return Err(Error::Busy);
            }
            let view = &state.projection_index.original(candidate.id)?.projection;
            if candidate.phase != ProjectionPhase::Active || view.phase() != candidate.phase {
                return Err(Error::Busy);
            }
            if view.revision != candidate.revision
                || view.access.id() != candidate.access
                || !ptr::eq(view.access.slot(), candidate.slot)
                || state.projection_grants(candidate.id)? != candidate.grants
            {
                return Err(Error::Busy);
            }
            next = state.next_context_projection_link(candidate.id)?;
        }
        if next.is_some() {
            return Err(Error::Busy);
        }
        Ok(())
    }

    /// The current shared-root provider admits only stable views and open
    /// source selections. Every admitted software subject must fit both
    /// physical audiences; the original member directory is read in this Turn.
    pub(in crate::basis::nest) fn validate_shared(
        &self,
        binding: ContextRef,
        held: &mut crate::metal::sync::treaty::TurnAccess<'_>,
    ) -> Result<(), Error> {
        self.qualification.check_open(held)?;
        let state = held.access(binding.state()).expect("original Nest");
        if !ptr::eq(
            state.cpu_qualification(binding.context())?,
            self.qualification,
        ) {
            return Err(Error::Scope);
        }
        self.check_set(binding, state)?;
        state.check_shared_dispatch(binding.context())?;
        for candidate in self.projections.iter().flatten() {
            let audiences =
                candidate.with_view(binding.nest, held, self.qualification, |view, _| {
                    if view.projection.phase() != ProjectionPhase::Active {
                        return Err(Error::Shut);
                    }
                    Ok(view.projection.access.audiences())
                })?;
            let state = held.access(binding.state()).expect("original Nest");
            for audience in audiences {
                let required = state.cpu_audience(binding.context(), Some(audience))?;
                if !audience.covers(required) {
                    return Err(Error::Scope);
                }
            }
        }
        Ok(())
    }

    /// The current independent native root has at most one leaf position.
    /// Bind must match the entire logical set, not just a supplied projection.
    pub(in crate::basis::nest) fn validate_single_source(
        &self,
        binding: ContextRef,
        held: &mut crate::metal::sync::treaty::TurnAccess<'_>,
        expected: Option<ProjectionId>,
        association: super::super::AssociationId,
    ) -> Result<(), Error> {
        self.qualification.check_open(held)?;
        let state = held.access(binding.state()).expect("original Nest");
        self.check_set(binding, state)?;
        if *state.context_unit_count(binding.context())? != 0 {
            return Err(Error::Scope);
        }
        let mut candidates = self.projections.iter().flatten();
        match (expected, candidates.next()) {
            (None, None) => Ok(()),
            (Some(id), Some(candidate)) if id == candidate.id && candidates.next().is_none() => {
                if !candidate.device_active(
                    binding.nest,
                    held,
                    self.qualification,
                    association.source(),
                    Some(association),
                )? {
                    return Err(Error::Shut);
                }
                Ok(())
            }
            // A requested binding that does not match the existing leaf
            // set is a native/logical state mismatch, not a different grant.
            _ => Err(Error::State),
        }
    }

    pub(crate) fn validate(
        &self,
        binding: ContextRef,
        held: &mut crate::metal::sync::treaty::TurnAccess<'_>,
        unit: crate::basis::unit::UnitId,
    ) -> Result<(), Error> {
        self.qualification.check_open(held)?;
        let state = held.access(binding.state()).expect("original Nest");
        if *state.projection_count(binding.context())? != self.projections.iter().flatten().count()
        {
            return Err(Error::Busy);
        }
        for view in self.projections.iter().flatten() {
            binding.nest.require_processor(held, binding.context())?;
            view.with_view(binding.nest, held, self.qualification, |record, _| {
                if record.projection.phase() != ProjectionPhase::Active {
                    return Err(Error::Shut);
                }
                if !record.projection.access.admits_unit(
                    binding.context(),
                    self.qualification.id(),
                    unit,
                ) {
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
        reservation: Option<super::super::AssociationId>,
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
        let mut next = mapping.projection_head;
        while let Some(id) = next {
            let view = self.projection_index.original(id)?;
            if view.projection.phase() != ProjectionPhase::Active {
                return Err(Error::Busy);
            }
            next = view.next;
        }
        Ok(range)
    }
}
