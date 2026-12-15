//! Sole admission and completion of an original logical protection revision.
use super::{
    EffectPosition, PROJECTION_PINS, PROJECTION_TURNS, ProtectRequest, View, ViewEdit, ViewId,
    ViewPhase, ViewProgress,
};
use crate::{
    basis::{
        cell::{self, AdoptedUse, Rights, UseCandidate},
        nest::{
            DeckPermit, Error, Nest, NestLocator, Phase, ProtectCompletion, ProtectId,
            ProtectOutcome, Qualification, State,
        },
        pend::HoldingAccess,
    },
    utils::sync::treaty::{TurnMode, TurnWorkspace},
};
use core::ptr;
use {limen_treaty::model::NestRange, metal::model::PhysicalRange};

// The provider prepares a proposed native effect before this check. Only
// the protected current revision can qualify its logical material change.
enum Change<'a> {
    Narrow,
    Widen {
        rights: Rights,
        replacement: &'a UseCandidate,
    },
}

impl<'a> Change<'a> {
    fn qualify(
        current: Rights,
        target: Rights,
        replacement: Option<&'a UseCandidate>,
    ) -> Result<Self, Error> {
        match (current, target, replacement) {
            (Rights::READ_WRITE | Rights::READ_EXECUTE, Rights::READ, None) => Ok(Self::Narrow),
            (
                Rights::READ,
                rights @ (Rights::READ_WRITE | Rights::READ_EXECUTE),
                Some(replacement),
            ) => Ok(Self::Widen {
                rights,
                replacement,
            }),
            _ => Err(Error::Scope),
        }
    }

    fn replacement(&self) -> Option<&UseCandidate> {
        match self {
            Self::Narrow => None,
            Self::Widen { replacement, .. } => Some(replacement),
        }
    }
}

impl State {
    /// Observe the exact active revision before the provider prepares a
    /// native protection effect. Final admission repeats these checks.
    pub(crate) fn protection_position(
        &mut self,
        id: ViewId,
        revision: u64,
        qualification: &'static Qualification,
        target: Rights,
        replacement: Option<&UseCandidate>,
    ) -> Result<(EffectPosition, NestRange, Rights), Error> {
        let view = self.refresh_view(id)?;
        if view.projection.phase() != ViewPhase::Active {
            return Err(Error::Busy);
        }
        if !ptr::eq(view.projection.qualification, qualification) {
            return Err(Error::Scope);
        }
        if view.projection.revision() != revision {
            return Err(Error::State);
        }
        Change::qualify(view.projection.rights(), target, replacement)?;
        Ok((
            view.projection.effect_position(),
            view.range,
            view.projection.rights(),
        ))
    }
}

impl Nest {
    /// Select the exact additional projection and current revision to change.
    pub fn prepare_protect(
        &self,
        id: ViewId,
        revision: u64,
        rights: Rights,
        permit: HoldingAccess<DeckPermit>,
    ) -> Result<ProtectRequest, Error> {
        let observed = self.observe_view(id)?;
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
}

impl NestLocator {
    /// Accept the complete target after the actual provider has prepared its
    /// unchanged native effect. `commit` transfers that exact preparation;
    /// it cannot fail and performs no hardware step.
    pub(crate) fn protect<const TURNS: usize>(
        self,
        id: ViewId,
        revision: u64,
        rights: Rights,
        input: Option<&UseCandidate>,
        operation: Option<HoldingAccess<DeckPermit>>,
        completion: Option<&'static ProtectCompletion>,
        qualification: &'static Qualification,
        effect: EffectPosition,
        range: NestRange,
        physical: PhysicalRange,
        native_rights: Rights,
        mode: TurnMode,
        commit: impl FnOnce(),
    ) -> Result<u64, Error> {
        let (slot, grants, recovery) = self.state().acquire(|state| {
            state.record(self.id())?;
            let original = state.refresh_view(id)?;
            if original.projection.phase() != ViewPhase::Active {
                return Err(Error::Busy);
            }
            let slot = original.projection.current.access.slot();
            let placement = original.placement;
            Ok::<_, Error>((
                slot,
                state.view_grants(id)?,
                state.placement_source(placement)?,
            ))
        })??;
        if input.is_some_and(|input| !ptr::eq(input.slot(), slot) || input.rights() != rights) {
            return Err(Error::Scope);
        }
        let mut workspace = TurnWorkspace::<TURNS>::new();
        let mut pins = [const { None }; TURNS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        plan.insert(self.state()).expect("original Nest");
        qualification.plan(&mut plan)?;
        slot.plan(&mut plan);
        if let Some(recovery) = recovery {
            recovery.source.plan(&mut plan).map_err(Error::Flat)?;
        }
        if let Some(receiver) = completion {
            receiver.plan(&mut plan);
        }
        if let Some(input) = input {
            input.plan_access(&mut plan).map_err(Error::Cell)?;
        }
        for grant in grants.into_iter().flatten() {
            grant.plan_admission(&mut plan).map_err(Error::Pend)?;
        }
        if let Some(permit) = operation {
            permit.plan(&mut plan).map_err(Error::Pend)?;
        }
        plan.acquire(mode, |held| {
            qualification.check_open(held)?;
            if let Some(permit) = operation
                && !permit
                    .resolve(held)
                    .map_err(Error::Pend)?
                    .admits_protect(id.context())
            {
                return Err(Error::Scope);
            }
            if let Some(recovery) = recovery {
                if !self.recovery_content(id.mapping(), recovery.source, held)? {
                    return Err(Error::Shut);
                }
                if !recovery.ceiling.covers(rights) {
                    return Err(Error::Scope);
                }
            }
            for grant in grants.into_iter().flatten() {
                grant.check_admission(held).map_err(Error::Pend)?;
            }
            if let Some(receiver) = completion {
                receiver.require_empty(held)?;
            }
            let (next, change) = {
                let (state, mut cell) = slot.together(held, self.state());
                let parent = state.record(self.id())?.phase;
                if parent == Phase::Draining
                    || (operation.is_some() && parent != Phase::Living)
                    || state.deck_phase(id.context())? != Phase::Living
                {
                    return Err(Error::Shut);
                }
                if state.view_grants(id)? != grants
                    || state.custody_position(id.context())? != Some(effect.custody)
                {
                    return Err(Error::Busy);
                }
                let original = state.refresh_view(id)?;
                if !original
                    .projection
                    .current
                    .access
                    .admission_open(&cell)
                    .map_err(Error::Cell)?
                {
                    return Err(Error::Cell(cell::Error::Shut));
                }
                let placement = original.placement;
                if original.range != range {
                    return Err(Error::Scope);
                }
                if input.is_some() {
                    state.allows_new_effect(range)?;
                }
                placement.check(state, self.id(), range)?;
                let original = state.refresh_view(id)?;
                if original.projection.phase() != ViewPhase::Active {
                    return Err(Error::Busy);
                }
                if !ptr::eq(original.projection.qualification, qualification)
                    || original.projection.effect_position() != effect
                    || effect.projection != id
                    || !original
                        .projection
                        .current
                        .access
                        .matches_scope(id.context(), qualification.id())
                {
                    return Err(Error::Scope);
                }
                if original.projection.current.revision != revision {
                    return Err(Error::State);
                }
                if original.projection.current.rights != native_rights {
                    return Err(Error::Cell(cell::Error::Access));
                }
                let change = Change::qualify(original.projection.current.rights, rights, input)?;
                let next = revision.checked_add(1).ok_or(Error::Exhausted)?;
                original
                    .projection
                    .current
                    .access
                    .check_protection(
                        &mut cell,
                        id.consumer(),
                        physical,
                        native_rights,
                        change.replacement(),
                    )
                    .map_err(Error::Cell)?;
                (next, change)
            };
            let (rights, access) = match change {
                Change::Narrow => (Rights::READ, TargetAccess::RetainCurrent),
                Change::Widen {
                    rights,
                    replacement,
                } => {
                    let audience = held
                        .access(self.state())
                        .expect("original Nest")
                        .source_audience(id.context(), qualification, replacement.audience)?;
                    let allowed = replacement
                        .check_prepared(held, audience)
                        .map_err(Error::Cell)?;
                    if !allowed.matches_scope(id.context(), qualification.id())
                        || !audience.matches_scope(id.context(), qualification.id())
                    {
                        return Err(Error::Scope);
                    }
                    let adopted = replacement
                        .accept(held, id.consumer(), audience)
                        .map_err(Error::Cell)?;
                    (rights, TargetAccess::Replace(adopted))
                }
            };
            // The first ownership transfer follows all rejectable checks.
            // Only infallible native custody and logical publication remain.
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
            commit();
            held.access(self.state())
                .expect("original Nest")
                .refresh_view(id)
                .expect("validated View")
                .projection
                .begin_protection(Protection {
                    completion,
                    revision: next,
                    rights,
                    access,
                });
            Ok(next)
        })?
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
}

impl View {
    /// Commit the fully effective target only after the original provider has
    /// established matching physical rights and completed the old revision.
    pub(super) fn apply_protection(
        &mut self,
        cell: &mut cell::CellTurn<'_>,
        id: ViewId,
        physical: PhysicalRange,
        rights: Rights,
    ) -> Result<Option<AdoptedUse>, Error> {
        if self.phase() != ViewPhase::Protecting {
            return Err(Error::State);
        }
        let target = self.target().ok_or(Error::State)?;
        if self.current.revision.checked_add(1) != Some(target.revision) {
            return Err(Error::State);
        }
        if rights != target.rights {
            return Err(Error::Cell(cell::Error::Access));
        }
        match &target.access {
            TargetAccess::RetainCurrent => self
                .current
                .access
                .narrow(cell, id.consumer(), physical)
                .map_err(Error::Cell)?,
            TargetAccess::Replace(replacement) => self
                .current
                .access
                .settle_replaced(cell, id.consumer(), replacement, physical)
                .map_err(Error::Cell)?,
        }
        let target = self.complete_protection();
        let retired = if let TargetAccess::Replace(replacement) = target.access {
            Some(core::mem::replace(&mut self.current.access, replacement))
        } else {
            None
        };
        self.current.revision = target.revision;
        self.current.rights = target.rights;
        Ok(retired)
    }
}

pub(super) struct RevisionAccess {
    pub(super) revision: u64,
    pub(super) rights: Rights,
    pub(super) access: AdoptedUse,
}

enum TargetAccess {
    RetainCurrent,
    Replace(AdoptedUse),
}

pub(super) struct Protection {
    pub(super) completion: Option<&'static ProtectCompletion>,
    pub(super) revision: u64,
    pub(super) rights: Rights,
    access: TargetAccess,
}

impl Protection {
    pub(super) fn replacement(&self) -> Option<&AdoptedUse> {
        match &self.access {
            TargetAccess::RetainCurrent => None,
            TargetAccess::Replace(access) => Some(access),
        }
    }
}
