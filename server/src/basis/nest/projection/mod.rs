//! Independent Mapping–Context projections, access changes and native withdrawal.

mod admission;
mod index;
mod protection;
mod retirement;

use super::{
    AssociationId, ContextId, ContextPermit, CustodyPosition, Error, MappingId, Nest, NestId,
    NestLocator, Placement, ProjectionRetirement, ProtectCompletion, ProtectId, Qualification,
    QualificationId, RequesterSlotId, State, address::mapping::Mapping,
};
use crate::{
    basis::{
        cell::{
            self, AcceptedAccess, AccessConsumer, AccessCursor, AccessId, PreparedAccess, Rights,
        },
        pend::{
            HOLDING_PINS, HOLDING_TURNS, HoldingAccess, RegisteredUse, Registration, UseTarget,
        },
    },
    metal::{
        identity::treaty::{Key, Slot},
        sync::treaty::{TurnMode, TurnWorkspace},
    },
};
pub use admission::ProjectRequest;
pub(crate) use admission::{
    ACTIVE_VIEW_PINS, ACTIVE_VIEW_TURNS, ContextViews, PROJECTION_PINS, PROJECTION_TURNS,
    ProjectPosition, ProjectionAdmission, UNIT_VIEW_LIMIT,
};
use core::ptr;
pub(super) use index::ProjectionIndex;
pub use index::ProjectionStorage;
use limen_treaty::model::NestRange;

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

/// The pending protection owns its material until commit or final withdrawal.
/// Changing phase alone must not discard this obligation.
enum ProjectionStage<Target> {
    Installing,
    Active,
    Protecting(Target),
    Removing(Option<Target>),
}

impl<Target> ProjectionStage<Target> {
    fn phase(&self) -> ProjectionPhase {
        match self {
            Self::Installing => ProjectionPhase::Installing,
            Self::Active => ProjectionPhase::Active,
            Self::Protecting(_) => ProjectionPhase::Protecting,
            Self::Removing(_) => ProjectionPhase::Removing,
        }
    }

    fn activate(&mut self) {
        assert!(matches!(self, Self::Installing));
        *self = Self::Active;
    }

    fn target(&self) -> Option<&Target> {
        match self {
            Self::Protecting(target) | Self::Removing(Some(target)) => Some(target),
            _ => None,
        }
    }

    fn begin_protection(&mut self, target: Target) {
        assert!(matches!(self, Self::Active));
        *self = Self::Protecting(target);
    }

    fn complete_protection(&mut self) -> Target {
        assert!(
            matches!(self, Self::Protecting(_)),
            "preflighted protection"
        );
        let Self::Protecting(target) = core::mem::replace(self, Self::Active) else {
            unreachable!("preflighted protection")
        };
        target
    }

    /// True exactly once, so the original Mapping's K decreases once.
    fn remove(&mut self) -> bool {
        if matches!(self, Self::Removing(_)) {
            return false;
        }
        let stage = core::mem::replace(self, Self::Removing(None));
        if let Self::Protecting(target) = stage {
            *self = Self::Removing(Some(target));
        }
        true
    }
}

/// Selection by the original address owner of one projection and one revision.
/// The receiving provider validates the operation holding
/// together with the live projection dependencies when admitting the change.
#[derive(Clone, Copy)]
pub struct ProtectRequest {
    pub(crate) completion: Option<&'static ProtectCompletion>,
    pub(crate) id: ProjectionId,
    pub(crate) revision: u64,
    pub(crate) rights: Rights,
    pub(crate) permit: HoldingAccess<ContextPermit>,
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
    mapping: MappingId,
    context: ContextId,
    position: Key<()>,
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
    pub(crate) fn target(self) -> UseTarget {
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

struct RevisionAccess {
    revision: u64,
    rights: Rights,
    access: AcceptedAccess,
}

enum TargetAccess {
    RetainCurrent,
    Replace(AcceptedAccess),
}

struct Protection {
    completion: Option<&'static ProtectCompletion>,
    revision: u64,
    rights: Rights,
    access: TargetAccess,
}

impl Protection {
    fn replacement(&self) -> Option<&AcceptedAccess> {
        match &self.access {
            TargetAccess::RetainCurrent => None,
            TargetAccess::Replace(access) => Some(access),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EffectPosition {
    pub(crate) custody: CustodyPosition,
    pub(crate) local: Option<Slot>,
    pub(crate) projection: ProjectionId,
}

/// An independently checked original requester scope for native mapping providers.
#[derive(Clone, Copy)]
pub(crate) struct RequesterAudience(cell::Audience);

impl RequesterAudience {
    pub(crate) fn into_audience(self) -> cell::Audience {
        self.0
    }

    pub(crate) fn qualified(context: ContextId, scope: QualificationId) -> Self {
        Self(cell::Audience::qualified_sources(context, scope))
    }

    pub(crate) fn slot(context: ContextId, slot: RequesterSlotId) -> Self {
        Self(cell::Audience::selected_source(context, slot))
    }

    pub(crate) fn association(original: AssociationId) -> Self {
        Self(cell::Audience::reserved_source(original))
    }
}

/// Outcome of the infallible handoff of the original native preparation.
/// Internal installation may still need native work; idle external and
/// fixed providers can already have a completed effect.
pub(crate) enum Installation {
    Pending,
    Complete,
}

pub(crate) struct Projection {
    current: RevisionAccess,
    stage: ProjectionStage<Protection>,
    retirement: Option<&'static ProjectionRetirement>,
    authorization: Option<RegisteredUse>,
    qualification: &'static Qualification,
    // The owning Context supplies the custody position and the Projection supplies the generation.
    effect: EffectPosition,
}

impl Projection {
    fn installing(
        rights: Rights,
        access: AcceptedAccess,
        authorization: Option<RegisteredUse>,
        effect: EffectPosition,
        qualification: &'static Qualification,
    ) -> Self {
        Self {
            current: RevisionAccess {
                rights,
                access,
                revision: 1,
            },
            authorization,
            effect,
            qualification,
            stage: ProjectionStage::Installing,
            retirement: None,
        }
    }

    pub(crate) fn adopt<'turn>(
        input: &PreparedAccess,
        id: ProjectionId,
        audience: cell::Audience,
        qualification: &'static Qualification,
        permit: Option<HoldingAccess<ContextPermit>>,
        span: Option<Registration>,
        custody: CustodyPosition,
        effect: Option<Slot>,
        held: &mut crate::metal::sync::treaty::TurnAccess<'turn>,
        install: impl FnOnce(&mut crate::metal::sync::treaty::TurnAccess<'turn>) -> Installation,
    ) -> Result<(Self, Option<RegisteredUse>), Error> {
        if custody.context() != id.context() {
            return Err(Error::Scope);
        }
        qualification.check_open(held)?;
        if !audience.matches_scope(id.context(), qualification.id()) {
            return Err(Error::Scope);
        }
        let allowed = input.check_prepared(held, audience).map_err(Error::Cell)?;
        if !allowed.matches_scope(id.context(), qualification.id()) {
            return Err(Error::Scope);
        }
        let span = span
            .map(|original| original.prepare_use(held, id.target()))
            .transpose()
            .map_err(Error::Pend)?;
        let context = permit
            .map(|original| original.prepare_use(held, id.target()))
            .transpose()
            .map_err(Error::Pend)?;
        let access = input
            .accept_after(
                held,
                id.consumer(),
                audience,
                &[span.as_ref(), context.as_ref()],
            )
            .map_err(Error::Cell)?;
        let span = span.map(|prepared| prepared.publish(held));
        let context = context.map(|prepared| prepared.publish(held));
        let (grant, span) = match context {
            Some(context) => (Some(context), span),
            None => (span, None),
        };
        // All fallible admission is complete. The native owner transfers its
        // original effect, not a mutable logical Projection.
        let installation = install(held);
        let mut projection = Self::installing(
            input.rights(),
            access,
            grant,
            EffectPosition {
                custody,
                local: effect,
                projection: id,
            },
            qualification,
        );
        if matches!(installation, Installation::Complete) {
            projection.activate();
        }
        Ok((projection, span))
    }

    pub(crate) fn phase(&self) -> ProjectionPhase {
        self.stage.phase()
    }

    fn activate(&mut self) {
        self.stage.activate();
    }

    fn target(&self) -> Option<&Protection> {
        self.stage.target()
    }

    fn begin_protection(&mut self, target: Protection) {
        self.stage.begin_protection(target);
    }

    fn complete_protection(&mut self) -> Protection {
        self.stage.complete_protection()
    }

    pub(crate) fn revision(&self) -> u64 {
        self.current.revision
    }

    pub(crate) fn rights(&self) -> Rights {
        self.current.rights
    }

    pub(crate) fn effect_position(&self) -> EffectPosition {
        self.effect
    }

    pub(crate) fn effect_slot(&self) -> Option<Slot> {
        self.effect.local
    }

    fn protect_completion(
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
}

pub(crate) struct View<'a> {
    mapping: &'a mut Mapping,
    pub(crate) placement: Placement,
    pub(crate) range: NestRange,
    projection: &'a mut Projection,
}

impl View<'_> {
    pub(crate) fn projection(&self) -> &Projection {
        self.projection
    }

    /// The native owner has confirmed this exact effect under the joined
    /// projection gates. Only the original Installing view can activate.
    pub(crate) fn activate(&mut self) {
        self.projection.activate();
    }

    fn mapping_open(&self) -> bool {
        self.mapping.admits_project()
    }

    pub(crate) fn remove(&mut self) {
        if self.projection.stage.remove() {
            self.mapping.views.begin_removal();
        }
    }
}

impl Projection {
    fn observation(&self, placement: Placement, range: NestRange) -> ProjectionObservation {
        ProjectionObservation {
            placement,
            range,
            rights: self.current.rights,
            access: self.current.access.id(),
            revision: self.current.revision,
            target: self.target().map(|target| (target.revision, target.rights)),
            target_access: self
                .target()
                .and_then(|target| target.replacement().map(AcceptedAccess::id)),
            phase: self.phase(),
        }
    }
}

impl State {
    /// A cooperative Unit may enter either shared installation only while all
    /// original views are stable. Walk the paid Context list under the same Nest
    /// Turn as Unit publication/dispatch, without searching unrelated Mappings.

    pub(crate) fn check_shared_dispatch(&mut self, context: ContextId) -> Result<(), Error> {
        let mut cursor = self.context_projection(context)?;
        while let Some(id) = cursor {
            let view = self.projection_index.original(id)?;
            if view.projection.phase() != ProjectionPhase::Active
                || !self
                    .address
                    .mappings
                    .original(id.mapping())?
                    .admits_project()
            {
                return Err(Error::Busy);
            }
            cursor = self.next_context_projection_link(id)?;
        }
        Ok(())
    }
    pub(crate) fn remove_projection(&mut self, id: ProjectionId) -> Result<(), Error> {
        self.refresh_view(id)?.remove();
        Ok(())
    }

    pub(crate) fn close_revision(&mut self, id: ProjectionId, revision: u64) -> Result<(), Error> {
        let mut view = self.refresh_view(id)?;
        if view.projection.current.revision != revision {
            return Err(Error::State);
        }
        view.remove();
        Ok(())
    }

    pub(crate) fn projection_requester(
        &mut self,
        id: ProjectionId,
    ) -> Result<RequesterSlotId, Error> {
        self.refresh_view(id)?
            .projection
            .current
            .access
            .requester(id.context())
            .ok_or(Error::Gone)
    }

    /// Borrow the original view and propagate its Mapping's explicit closure.
    /// This can enter Removing and update K; it is not a read-only lookup.
    pub(in crate::basis::nest) fn refresh_view(
        &mut self,
        id: ProjectionId,
    ) -> Result<View<'_>, Error> {
        let mut view = self.original_view(id)?;
        if !view.mapping_open() {
            view.remove();
        }
        Ok(view)
    }

    pub(super) fn original_view(&mut self, id: ProjectionId) -> Result<View<'_>, Error> {
        let mapping = self.address.mappings.original(id.mapping())?;
        let (placement, range) = (mapping.placement, mapping.range);
        let projection = &mut self.projection_index.original_mut(id)?.projection;
        Ok(View {
            mapping,
            placement,
            range,
            projection,
        })
    }

    pub(crate) fn projection_observation(
        &mut self,
        id: ProjectionId,
    ) -> Result<ProjectionObservation, Error> {
        self.record(id.mapping().nest())?;
        let view = self.refresh_view(id)?;
        Ok(view.projection.observation(view.placement, view.range))
    }

    pub(crate) fn revoke_projection(
        &mut self,
        id: ProjectionId,
        authorization: Registration,
    ) -> Result<(), Error> {
        if !self.projection_grants(id)?.contains(&Some(authorization)) {
            return Err(Error::Scope);
        }
        self.refresh_view(id)?.remove();
        Ok(())
    }
}

impl Nest {
    /// Snapshot of the stored revision, accesses and last recorded phase.
    /// An ancestor can already be closed while discovery is pending. Even
    /// Active is only diagnostic: a native step checks the live gates with
    /// the Cell and the original Nest, and a Unit enters via its ExecutionRef.
    /// Observation also propagates an explicitly closed Mapping to this view.
    pub fn observe_projection(&self, id: ProjectionId) -> Result<ProjectionObservation, Error> {
        self.state
            .acquire(|state| state.projection_observation(id))?
    }

    /// Return K (projections yet to enter Removing) and R (all unsettled projections)
    /// from one observation of the original address relation.
    pub fn mapping_projection_counts(&self, id: MappingId) -> Result<(usize, usize), Error> {
        self.state.acquire(|state| {
            state.record(id.nest())?;
            let mapping = state.address.mappings.original(id)?;
            Ok(mapping.views.counts())
        })?
    }

    /// Read one live or withdrawing identity from the original Mapping. Start
    /// with None. If a previously returned position retires, restart at the head.
    pub fn next_mapping_projection(
        &self,
        id: MappingId,
        after: Option<ProjectionId>,
    ) -> Result<Option<ProjectionId>, Error> {
        self.state.acquire(|state| {
            state.record(id.nest())?;
            let mapping = state.address.mappings.original(id)?;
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
    pub fn unproject(&self, id: ProjectionId, revision: u64) -> Result<(), Error> {
        self.state.acquire(|state| {
            state.record(id.mapping().nest())?;
            state.close_revision(id, revision)
        })?
    }

    /// Join the address owner with the additional Context's Unproject holding
    /// to close the committed revision. Retirement survives the requester
    /// and keeps both sides of an in-flight protection until native withdrawal.
    pub fn unproject_authorized(
        &'static self,
        id: ProjectionId,
        revision: u64,
        permit: HoldingAccess<ContextPermit>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let binding = NestLocator::new(self, id.mapping().nest());
        let mut space = TurnWorkspace::<{ 1 + HOLDING_TURNS }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = space.plan_with_pins(&mut pins);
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

impl Nest {
    /// Accept one discovered use of an exactly closed Cell into the same
    /// monotonic Mapping retirement as Unmap for the sole projection. An in-flight Protect may
    /// have two uses, both of which remain owned until native settlement.
    /// This is a trusted discovery handoff, not ordinary DELETE authority.
    pub fn accept_closed_access(
        &'static self,
        nest: NestId,
        cursor: &mut AccessCursor,
        consumer: AccessConsumer,
        access: AccessId,
        mode: TurnMode,
    ) -> Result<(), Error> {
        if !ProjectionId::accepts_target(nest, consumer.0) {
            return Err(Error::Scope);
        }
        let binding = NestLocator::new(self, nest);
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
                let mut original = state.refresh_view(projection).map_err(|_| Error::State)?;
                let owns = |original: &AcceptedAccess| {
                    original.id() == access && ptr::eq(original.slot(), slot)
                };
                if !owns(&original.projection.current.access)
                    && !original
                        .projection
                        .target()
                        .and_then(|target| target.replacement())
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
}
impl State {
    pub(crate) fn projection_retained(&mut self, id: ProjectionId) -> Result<bool, Error> {
        match self.refresh_view(id) {
            Ok(_) => Ok(true),
            Err(Error::Gone) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// All current leaves at this address must be stable before we promise
    /// that no later installation or expansion can bypass the exclusion.
    pub(crate) fn exclusion_range(
        &mut self,
        id: ProjectionId,
        source: RequesterSlotId,
        reservation: Option<AssociationId>,
    ) -> Result<NestRange, Error> {
        let original = self.refresh_view(id)?;
        let range = original.range;
        if !original
            .projection
            .current
            .access
            .admits_requester(id.context(), source, reservation)
        {
            return Err(Error::Scope);
        }
        let mapping = self.address.mappings.original(id.mapping())?;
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

#[cfg(test)]
#[path = "../../../../tests/basis/nest/lifecycle.rs"]
mod tests;
