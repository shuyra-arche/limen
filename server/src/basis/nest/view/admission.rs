//! Exact live projection admission and complete bounded Context discovery.
use super::{EffectPosition, Installation, View};
use super::{ViewEdit, ViewId, ViewPhase, ViewProgress};
use crate::{
    basis::{cell::UseCandidate, nest::CustodyPosition, pend::RegisteredUse},
    utils::identity::treaty::Slot,
};
use crate::{
    basis::{
        cell::{self, AdoptedUse, Rights, UseId},
        flat::BoundSource,
        nest::{
            DeckId, DeckLocator, DeckPermit, Error, MemoId, MemoObservation, Nest, NestLocator,
            Phase, Placement, ProtectOutcome, Qualification, State,
        },
        pend::{CHAIN_TURNS, HOLDING_PINS, HoldingAccess, Registration},
    },
    utils::sync::treaty::{TurnMode, TurnWorkspace},
};
use core::ptr;
use metal::model::PhysicalRange;

/// The trusted address owner selects both endpoints. The receiving Context
/// must still join the original Context branch and Cell in the publication.
#[derive(Clone, Copy)]
pub struct ProjectRequest {
    pub(crate) mapping: MemoId,
    pub(crate) context: DeckId,
    pub(crate) rights: Rights,
    pub(crate) permit: HoldingAccess<DeckPermit>,
}

impl ProjectRequest {
    pub fn context(self) -> DeckId {
        self.context
    }
}

pub(crate) type ProjectPosition = (MemoObservation, ViewId, Option<Registration>);

impl State {
    pub(crate) fn project_position(
        &mut self,
        request: ProjectRequest,
    ) -> Result<ProjectPosition, Error> {
        let context = request.context;
        if self.record(context.nest())?.phase != Phase::Living
            || self.deck_phase(context)? != Phase::Living
        {
            return Err(Error::Shut);
        }
        let mapping = self.address.mappings.original(request.mapping)?;
        let relation = mapping.relation();
        if !mapping.admits_project() {
            return Err(Error::Shut);
        }
        if self.at_endpoints(request.mapping, context)?.is_some() {
            return Err(Error::Conflict);
        }
        self.allows_new_effect(relation.range)?;
        relation
            .placement
            .check(self, context.nest(), relation.range)?;
        let span = match relation.placement {
            Placement::Reserved(id) => self.address.spans.authorization(id)?,
            Placement::Standalone => None,
        };
        let id = self.projection_index.prepare(request.mapping, context)?;
        Ok((relation, id, span))
    }
}

impl Nest {
    pub fn prepare_project(
        &self,
        mapping: MemoId,
        context: DeckId,
        permit: HoldingAccess<DeckPermit>,
        rights: Rights,
    ) -> Result<ProjectRequest, Error> {
        if mapping.nest() != context.nest() {
            return Err(Error::Scope);
        }
        let request = ProjectRequest {
            mapping,
            context,
            rights,
            permit,
        };
        self.state.acquire(|state| {
            state.project_position(request)?;
            Ok(request)
        })?
    }
}

// A view joins its Nest, qualification, physical Cell, and any original
// recovery source. Stable views retain three grant chains; a protection
// wave may retain a fourth. The recovery source owns two founding pins.
pub(crate) const ACTIVE_VIEW_TURNS: usize = 3 + BoundSource::TURNS + 3 * CHAIN_TURNS;
pub(crate) const ACTIVE_VIEW_PINS: usize = BoundSource::PINS + 3 * HOLDING_PINS;
pub(crate) const PROJECTION_TURNS: usize = 3 + BoundSource::TURNS + 4 * CHAIN_TURNS;
pub(crate) const PROJECTION_PINS: usize = BoundSource::PINS + 4 * HOLDING_PINS;

impl NestLocator {
    pub(crate) fn require_deck(
        self,
        held: &mut crate::utils::sync::treaty::TurnAccess<'_>,
        context: DeckId,
    ) -> Result<(), Error> {
        held.access(self.state())
            .expect("original Nest")
            .deck_phase(context)?;
        Ok(())
    }

    // Order each native step claim and each positive completion against the
    // original Cell and the whole continuous grant. A step claimed before a
    // close stays covered by the retained access until native withdrawal.
    pub(crate) fn finish_protect<F: FnOnce()>(
        self,
        id: ViewId,
        qualification: &'static Qualification,
        mode: TurnMode,
        check: impl FnOnce(&ViewEdit<'_>) -> Result<(PhysicalRange, Rights, F), Error>,
    ) -> Result<ViewProgress, Error> {
        let admission = self.view_admission(id)?;
        let completion = self.state().acquire(|state| {
            Ok::<_, Error>(state.refresh_view(id)?.projection.protect_completion(id))
        })??;
        let mut workspace = TurnWorkspace::<{ PROJECTION_TURNS + 1 }>::new();
        let mut pins = [const { None }; PROJECTION_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        plan.insert(self.state()).expect("original Nest");
        qualification.plan(&mut plan)?;
        admission.plan(&mut plan)?;
        if let Some((_, receiver)) = completion {
            receiver.plan(&mut plan);
        }
        plan.acquire(mode, |held| {
            let state = held.access(self.state()).expect("original Nest");
            let current = state.refresh_view(id)?.projection.protect_completion(id);
            let key = |(ticket, receiver)| (ticket, ptr::from_ref(receiver));
            if current.map(key) != completion.map(key) {
                return Err(Error::Busy);
            }
            self.require_deck(held, id.context())?;
            let (progress, retired) =
                admission.with_refreshed_view(self, held, qualification, |view, cell| {
                    if view.projection.phase() != ViewPhase::Protecting {
                        return Ok((ViewProgress::Pending, None));
                    }
                    let (physical, rights, finish_native) = check(&view)?;
                    let retired = view
                        .projection
                        .apply_protection(cell, id, physical, rights)?;
                    finish_native();
                    Ok((ViewProgress::Active, retired))
                })?;
            if let Some(original) = retired {
                assert_eq!(progress, ViewProgress::Active);
                original
                    .registration()
                    .unregister(held)
                    .expect("original replaced physical registration");
            }
            if progress == ViewProgress::Active
                && let Some((ticket, receiver)) = completion
            {
                receiver.complete(held, ticket, ProtectOutcome::Applied(ticket));
            }
            Ok(progress)
        })?
    }

    /// Acquire the original gates and propagate closure before the native step.
    pub(crate) fn with_refreshed_view<R>(
        self,
        id: ViewId,
        qualification: &'static Qualification,
        mode: TurnMode,
        operation: impl FnOnce(ViewEdit<'_>, &mut cell::CellTurn<'_>) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let original = self.view_admission(id)?;
        let mut workspace = TurnWorkspace::<PROJECTION_TURNS>::new();
        let mut pins = [const { None }; PROJECTION_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        plan.insert(self.state()).expect("original Nest");
        qualification.plan(&mut plan)?;
        original.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            original.with_refreshed_view(self, held, qualification, operation)
        })?
    }

    pub(crate) fn view_admission(self, id: ViewId) -> Result<ViewAdmission, Error> {
        self.state().acquire(|state| {
            let placement = state.address.mappings.original(id.mapping())?.placement;
            let record = state.projection_index.original(id)?;
            let view = &record.projection;
            let phase = view.phase();
            let grants = if phase == ViewPhase::Removing {
                [None; 4]
            } else {
                record.grants()
            };
            let recovery = match placement {
                Placement::Reserved(span) if state.address.spans.is_recoverable(span)? => {
                    Some(self.slot)
                }
                _ => None,
            };
            Ok(ViewAdmission {
                id,
                slot: view.current.access.slot(),
                grants,
                recovery,
                revision: view.revision(),
                access: view.current.access.id(),
                phase,
                qualification: view.qualification,
                target: view.protection_snapshot(),
            })
        })?
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct ProtectionSnapshot {
    revision: u64,
    rights: Rights,
    replacement: Option<UseId>,
}

impl View {
    fn protection_snapshot(&self) -> Option<ProtectionSnapshot> {
        self.target().map(|target| ProtectionSnapshot {
            revision: target.revision,
            rights: target.rights,
            replacement: target.replacement().map(AdoptedUse::id),
        })
    }
}

/// Discover the original physical and grant Turns once; revalidate their
/// authority together with the caller's other admission and hardware state.
#[derive(Clone, Copy)]
pub(crate) struct ViewAdmission {
    pub(super) id: ViewId,
    slot: &'static cell::CellStorage,
    grants: [Option<Registration>; 4],
    recovery: Option<&'static Nest>,
    revision: u64,
    access: UseId,
    phase: ViewPhase,
    qualification: &'static Qualification,
    target: Option<ProtectionSnapshot>,
}

impl ViewAdmission {
    pub(crate) fn qualification(&self) -> &'static Qualification {
        self.qualification
    }

    // A phase transition may keep the exact material. Only admission of a
    // stable Deck requires an Active snapshot and an Active current View.
    fn matches_projection(&self, view: &View) -> bool {
        ptr::eq(view.qualification, self.qualification)
            && view.revision() == self.revision
            && view.current.access.id() == self.access
            && view.protection_snapshot() == self.target
            && ptr::eq(view.current.access.slot(), self.slot)
    }

    /// An Active revision has passed its provider's synchronization boundary.
    /// The original gates and declared revision still apply at observation.
    pub(crate) fn accessible(
        &self,
        binding: NestLocator,
        held: &mut crate::utils::sync::treaty::TurnAccess<'_>,
        revision: u64,
    ) -> Result<bool, Error> {
        self.inspect_open(binding, held, Error::Shut, |projection| {
            let current = projection.current.revision == revision;
            let pending = projection
                .target()
                .is_some_and(|target| target.revision == revision);
            match projection.phase() {
                ViewPhase::Active if current => Ok(true),
                ViewPhase::Installing if current => Ok(false),
                ViewPhase::Protecting if current || pending => Ok(false),
                _ => Err(Error::Shut),
            }
        })
    }

    pub(crate) fn plan(
        &self,
        plan: &mut crate::utils::sync::treaty::TurnPlan<'_, '_>,
    ) -> Result<(), Error> {
        self.qualification.plan(plan)?;
        if let Some(nest) = self.recovery {
            nest.plan_recovery_view(self.id, plan)?;
        }
        self.slot.plan(plan);
        for grant in self.grants.into_iter().flatten() {
            grant.plan_admission(plan).map_err(Error::Pend)?;
        }
        Ok(())
    }

    /// Propagate closure, then report whether this source still has an Active View.
    pub(crate) fn refresh_for_source(
        &self,
        binding: NestLocator,
        held: &mut crate::utils::sync::treaty::TurnAccess<'_>,
        qualification: &'static Qualification,
        source: crate::basis::nest::PierId,
        reservation: Option<crate::basis::nest::LinkId>,
    ) -> Result<bool, Error> {
        self.with_refreshed_view(binding, held, qualification, |view, _| {
            if !view.projection.current.access.admits_requester(
                self.id.context(),
                source,
                reservation,
            ) {
                return Err(Error::Scope);
            }
            Ok(view.projection.phase() == ViewPhase::Active)
        })
    }

    /// A closed gate starts withdrawal before the operation. Even if the
    /// operation refuses admission, Removing and the Memo count change stand.
    pub(crate) fn with_refreshed_view<R>(
        &self,
        binding: NestLocator,
        held: &mut crate::utils::sync::treaty::TurnAccess<'_>,
        qualification: &'static Qualification,
        operation: impl FnOnce(ViewEdit<'_>, &mut cell::CellTurn<'_>) -> Result<R, Error>,
    ) -> Result<R, Error> {
        self.join(binding, held, qualification, |mut view, cell, open| {
            if !open {
                view.remove();
            }
            operation(view, cell)
        })
    }

    /// Observation never starts withdrawal. A closed gate prevents the
    /// callback from seeing a revision or performing a native access.
    pub(super) fn inspect_open<R>(
        &self,
        binding: NestLocator,
        held: &mut crate::utils::sync::treaty::TurnAccess<'_>,
        closed: Error,
        observe: impl FnOnce(&View) -> Result<R, Error>,
    ) -> Result<R, Error> {
        self.join(binding, held, self.qualification, |view, _, open| {
            if !open {
                return Err(closed);
            }
            observe(view.projection())
        })
    }

    fn join<R>(
        &self,
        binding: NestLocator,
        held: &mut crate::utils::sync::treaty::TurnAccess<'_>,
        qualification: &'static Qualification,
        operation: impl FnOnce(ViewEdit<'_>, &mut cell::CellTurn<'_>, bool) -> Result<R, Error>,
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
        if !ptr::eq(qualification, self.qualification) {
            return Err(Error::Scope);
        }
        let scope_open = self.qualification.is_open(held);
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
        // The original v2 address owner may continue its existing Span while
        // its Context stays Open. General domains acquire no such permission.
        let nest_open = parent.phase == Phase::Living
            || (parent.domain.is_none() && parent.phase == Phase::Closing);
        let mapping = state.address.mappings.original(id.mapping())?;
        let (placement, range) = (mapping.placement, mapping.range);
        let placement_open = match placement.check(state, binding.id(), range) {
            Ok(()) => true,
            Err(Error::Shut) => false,
            Err(error) => return Err(error),
        };
        let context_open = state.deck_phase(id.context())? == Phase::Living;
        let current_grants = state.view_grants(id)?;
        let current_custody = state.custody_position(id.context())?;
        let mapping = state.original_view(id)?;
        if current_custody != Some(mapping.projection.effect_position().custody)
            || mapping.projection.effect_position().projection != id
            || !self.matches_projection(mapping.projection)
            || (self.phase != ViewPhase::Removing && current_grants != self.grants)
        {
            return Err(Error::Busy);
        }
        let matches_scope =
            |access: &AdoptedUse| access.matches_scope(id.context(), qualification.id());
        if !matches_scope(&mapping.projection.current.access)
            || mapping
                .projection
                .target()
                .and_then(|target| target.replacement())
                .is_some_and(|access| !matches_scope(access))
        {
            return Err(Error::Scope);
        }
        let open = scope_open
            && context_open
            && grant_open
            && nest_open
            && placement_open
            && mapping.memo_open()
            && mapping
                .projection
                .current
                .access
                .admission_open(&cell)
                .map_err(Error::Cell)?;
        operation(mapping, &mut cell, open)
    }
}

/// Unit publication uses the current three-view supervisor profile.
/// Other source admissions supply their actual prepaid projection bound.
pub(crate) const UNIT_VIEW_LIMIT: usize = 3;

/// Bounded discovery, not an authority or a second projection directory.
pub(crate) struct DeckViews<const N: usize> {
    projections: [Option<ViewAdmission>; N],
    qualification: &'static Qualification,
}

impl DeckLocator {
    pub(crate) fn unit_views(
        self,
        qualification: &'static Qualification,
    ) -> Result<DeckViews<UNIT_VIEW_LIMIT>, Error> {
        self.deck_views(qualification)
    }

    pub(crate) fn deck_views<const N: usize>(
        self,
        qualification: &'static Qualification,
    ) -> Result<DeckViews<N>, Error> {
        let (count, mut next) = self.state().acquire(|state| {
            Ok::<_, Error>((
                state.view_count(self.context())?,
                state.deck_view(self.context())?,
            ))
        })??;
        if count > N {
            return Err(Error::Capacity);
        }
        let mut views = DeckViews {
            projections: [None; N],
            qualification,
        };
        for entry in &mut views.projections {
            let Some(id) = next else {
                break;
            };
            *entry = Some(self.nest.view_admission(id)?);
            next = self
                .state()
                .acquire(|state| state.next_deck_view_link(id))??;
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

impl<const N: usize> DeckViews<N> {
    pub(crate) fn plan(
        &self,
        plan: &mut crate::utils::sync::treaty::TurnPlan<'_, '_>,
    ) -> Result<(), Error> {
        self.qualification.plan(plan)?;
        for view in self.projections.iter().flatten() {
            // A nonactive snapshot cannot admit a new subject. Do not
            // budget its pending protection paths as stable views, but leave
            // the rejection to the protected logical check below.
            if view.phase == ViewPhase::Active {
                view.plan(plan)?;
            }
        }
        Ok(())
    }

    fn check_set(&self, binding: DeckLocator, state: &mut State) -> Result<(), Error> {
        if state.view_count(binding.context())? != self.projections.iter().flatten().count() {
            return Err(Error::Busy);
        }
        let mut next = state.deck_view(binding.context())?;
        for candidate in self.projections.iter().flatten() {
            if next != Some(candidate.id) {
                return Err(Error::Busy);
            }
            let record = state.projection_index.original(candidate.id)?;
            if candidate.phase != ViewPhase::Active
                || record.projection.phase() != ViewPhase::Active
                || !candidate.matches_projection(&record.projection)
                || record.grants() != candidate.grants
            {
                return Err(Error::Busy);
            }
            next = state.next_deck_view_link(candidate.id)?;
        }
        if next.is_some() {
            return Err(Error::Busy);
        }
        Ok(())
    }

    /// The current shared-root provider admits only stable views and open
    /// source selections. Every admitted software subject must fit both
    /// physical audiences; the original member directory is read in this Turn.
    pub(crate) fn refresh_for_shared_root(
        &self,
        binding: DeckLocator,
        held: &mut crate::utils::sync::treaty::TurnAccess<'_>,
    ) -> Result<(), Error> {
        self.qualification.check_open(held)?;
        let state = held.access(binding.state()).expect("original Nest");
        self.check_set(binding, state)?;
        state.check_shared_dispatch(binding.context())?;
        for candidate in self.projections.iter().flatten() {
            let audiences = candidate.with_refreshed_view(
                binding.nest,
                held,
                self.qualification,
                |view, _| {
                    if view.projection.phase() != ViewPhase::Active {
                        return Err(Error::Shut);
                    }
                    Ok(view.projection.current.access.audiences())
                },
            )?;
            let state = held.access(binding.state()).expect("original Nest");
            for audience in audiences {
                let required =
                    state.source_audience(binding.context(), self.qualification, audience)?;
                if !audience.covers(required) {
                    return Err(Error::Scope);
                }
            }
        }
        Ok(())
    }

    /// The current independent native root has at most one leaf position.
    /// Bind must match the entire logical set, not just a supplied projection.
    pub(crate) fn refresh_for_single_source(
        &self,
        binding: DeckLocator,
        held: &mut crate::utils::sync::treaty::TurnAccess<'_>,
        expected: Option<ViewId>,
        association: crate::basis::nest::LinkId,
    ) -> Result<(), Error> {
        self.qualification.check_open(held)?;
        let state = held.access(binding.state()).expect("original Nest");
        self.check_set(binding, state)?;
        if state.deck_unit_count(binding.context())? != 0 {
            return Err(Error::Scope);
        }
        let mut candidates = self.projections.iter().flatten();
        match (expected, candidates.next()) {
            (None, None) => Ok(()),
            (Some(id), Some(candidate)) if id == candidate.id && candidates.next().is_none() => {
                if !candidate.refresh_for_source(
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

    /// A rejected Unit can still have propagated closure to a visited View.
    pub(crate) fn refresh_for_unit(
        &self,
        binding: DeckLocator,
        held: &mut crate::utils::sync::treaty::TurnAccess<'_>,
        unit: crate::basis::unit::UnitId,
    ) -> Result<(), Error> {
        self.qualification.check_open(held)?;
        let state = held.access(binding.state()).expect("original Nest");
        if state.view_count(binding.context())? != self.projections.iter().flatten().count() {
            return Err(Error::Busy);
        }
        for view in self.projections.iter().flatten() {
            binding.nest.require_deck(held, binding.context())?;
            if view.phase != ViewPhase::Active {
                // No physical path for this snapshot was planned. Under
                // the original Nest, distinguish a stable refusal from a
                // revision which requires rediscovery before admission.
                let state = held.access(binding.state()).expect("original Nest");
                let current = state.original_view(view.id)?.projection.phase();
                return Err(if current == ViewPhase::Active {
                    Error::Busy
                } else {
                    Error::Shut
                });
            }
            view.with_refreshed_view(binding.nest, held, self.qualification, |record, _| {
                if record.projection.phase() != ViewPhase::Active {
                    return Err(Error::Shut);
                }
                if !record.projection.current.access.admits_unit(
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

impl View {
    pub(crate) fn adopt<'turn>(
        input: &UseCandidate,
        id: ViewId,
        audience: cell::Audience,
        qualification: &'static Qualification,
        permit: Option<HoldingAccess<DeckPermit>>,
        span: Option<Registration>,
        custody: CustodyPosition,
        effect: Option<Slot>,
        held: &mut crate::utils::sync::treaty::TurnAccess<'turn>,
        install: impl FnOnce(&mut crate::utils::sync::treaty::TurnAccess<'turn>) -> Installation,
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
        // original effect, not a mutable logical View.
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
}
