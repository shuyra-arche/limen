//! Exact live projection admission and complete bounded Context discovery.
use super::{View, ViewEdit, ViewId, ViewPhase};
use crate::{
    basis::{
        cell::{self, AdoptedUse, Rights, UseId},
        flat::BoundSource,
        nest::{
            DeckId, DeckLocator, Error, Nest, NestLocator, Phase, Placement, Qualification, State,
        },
        pend::{CHAIN_TURNS, HOLDING_PINS, Registration},
    },
    utils::sync::treaty::{TurnMode, TurnWorkspace},
};
use core::ptr;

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
