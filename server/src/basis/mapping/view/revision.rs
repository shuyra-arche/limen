//! Sole admission and completion of an original logical protection revision.
use super::{
    EffectPosition, Key, VIEW_PINS, VIEW_TURNS, View, ViewEdit, ViewId, ViewPhase, ViewProgress,
};
use crate::{
    basis::{
        mapping::{
            DeckId, DeckPermit, Error, NestLocator, NestStorage, Phase, ProtectCompletion,
            ProtectId, ProtectOutcome, Qualification, State,
        },
        material::{self, Rights, grip},
        pend::HoldingAccess,
    },
    utils::{
        identity::treaty::Slot,
        sync::treaty::{TurnMode, TurnWorkspace},
    },
};
use core::ptr;
use {limen_treaty::model::NestRange, metal::model::PhysicalRange};

/// Selection by the original address owner of one view and one revision.
/// The receiving provider validates the operation holding
/// together with the live view dependencies when admitting the change.
#[derive(Clone, Copy)]
pub struct ProtectRequest {
    pub(crate) completion: Option<&'static ProtectCompletion>,
    pub(crate) id: ViewId,
    pub(crate) revision: u64,
    pub(crate) rights: Rights,
    pub(crate) permit: HoldingAccess<DeckPermit>,
}

impl ProtectRequest {
    pub fn with_completion(self, receiver: &'static ProtectCompletion) -> Self {
        Self {
            completion: Some(receiver),
            ..self
        }
    }

    pub fn deck(self) -> DeckId {
        self.id.deck()
    }
}

// The presence of a second physical use distinguishes widening from
// narrowing. Only a validated, non-wrapping successor can be admitted.
pub(super) fn check_change(current: Rights, target: Rights, replacing: bool) -> Result<(), Error> {
    match (current, target, replacing) {
        (Rights::READ_WRITE | Rights::READ_EXECUTE, Rights::READ, false)
        | (Rights::READ, Rights::READ_WRITE | Rights::READ_EXECUTE, true) => Ok(()),
        _ => Err(Error::Scope),
    }
}

pub(super) fn successor(revision: u64) -> Result<u64, Error> {
    revision.checked_add(1).ok_or(Error::Exhausted)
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
        replacement: Option<&grip::Hint>,
    ) -> Result<(EffectPosition, Slot, NestRange, Rights), Error> {
        let edit = self.refresh_view(id)?;
        if edit.view.phase() != ViewPhase::Active {
            return Err(Error::Busy);
        }
        if !ptr::eq(edit.view.qualification, qualification) {
            return Err(Error::Scope);
        }
        if edit.view.revision() != revision {
            return Err(Error::State);
        }
        check_change(edit.view.rights(), target, replacement.is_some())?;
        let ticket = edit.view.effect_position(id)?;
        let (range, rights) = (edit.range(), edit.view.rights());
        let custody = self.custody_position(id.deck())?.ok_or(Error::Scope)?;
        Ok((ticket, custody.slot, range, rights))
    }
}

impl NestStorage {
    /// Select the exact additional view and current revision to change.
    pub fn prepare_protect(
        &self,
        id: ViewId,
        revision: u64,
        rights: Rights,
        permit: HoldingAccess<DeckPermit>,
    ) -> Result<ProtectRequest, Error> {
        let observed = self.observe_view(id)?;
        if observed.revision() != revision {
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

impl NestLocator<'static> {
    /// Accept the complete target after the actual provider has prepared its
    /// unchanged native effect. `commit` transfers that exact preparation;
    /// it cannot fail and performs no hardware step.
    pub(crate) fn protect<const TURNS: usize>(
        self,
        effect: EffectPosition,
        revision: u64,
        rights: Rights,
        input: Option<&grip::Hint>,
        operation: Option<HoldingAccess<DeckPermit>>,
        completion: Option<&'static ProtectCompletion>,
        qualification: &'static Qualification,
        custody: Slot,
        range: NestRange,
        physical: PhysicalRange,
        native_rights: Rights,
        mode: TurnMode,
        commit: impl FnOnce(),
    ) -> Result<u64, Error> {
        let (id, local) = effect;
        let (slot, grants, recovery) = self.state().acquire(|state| {
            state.nest(self.id())?;
            let original = state.refresh_view(id)?;
            if original.view.phase() != ViewPhase::Active {
                return Err(Error::Busy);
            }
            let slot = original.view.access.slot();
            let placement = original.placement();
            Ok::<_, Error>((
                slot,
                state.view_grants(id)?,
                state.placement_source(placement)?.copied(),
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
            recovery.plan(&mut plan).map_err(Error::Flat)?;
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
                    .admits_protect(id.deck())
            {
                return Err(Error::Scope);
            }
            if recovery.is_some() {
                let ceiling = self.recovery_ceiling(id.memo(), held)?.ok_or(Error::Shut)?;
                if !ceiling.covers(rights) {
                    return Err(Error::Scope);
                }
            }
            for grant in grants.into_iter().flatten() {
                grant.check_admission(held).map_err(Error::Pend)?;
            }
            if let Some(receiver) = completion {
                receiver.require_empty(held)?;
            }
            let next = {
                let (state, mut cell) = slot.together(held, self.state());
                let parent = state.nest(self.id())?.phase;
                if parent == Phase::Draining
                    || (operation.is_some() && parent != Phase::Living)
                    || state.deck(id.deck())?.phase() != Phase::Living
                {
                    return Err(Error::Shut);
                }
                if state.view_grants(id)? != grants
                    || state
                        .custody_position(id.deck())?
                        .map(|position| position.slot)
                        != Some(custody)
                {
                    return Err(Error::Busy);
                }
                let original = state.refresh_view(id)?;
                if !original
                    .view
                    .access
                    .admission_open(&cell)
                    .map_err(Error::Cell)?
                {
                    return Err(Error::Cell(material::Error::Shut));
                }
                let placement = original.placement();
                if original.range() != range {
                    return Err(Error::Scope);
                }
                if input.is_some() {
                    state.allows_new_effect(range)?;
                }
                state.check_placement(self.id(), placement, range)?;
                let original = state.refresh_view(id)?;
                if original.view.phase() != ViewPhase::Active {
                    return Err(Error::Busy);
                }
                if !ptr::eq(original.view.qualification, qualification)
                    || original.view.effect_slot() != Some(local)
                    || !original
                        .view
                        .audience
                        .matches_scope(id.deck(), qualification.id())
                {
                    return Err(Error::Scope);
                }
                if original.view.revision != revision {
                    return Err(Error::State);
                }
                if original.view.rights != native_rights {
                    return Err(Error::Cell(material::Error::Access));
                }
                check_change(original.view.rights, rights, input.is_some())?;
                let next = successor(revision)?;
                original
                    .view
                    .access
                    .check_protection(&mut cell, id.consumer(), physical, native_rights, input)
                    .map_err(Error::Cell)?;
                next
            };
            let replacement = match input {
                None => None,
                Some(replacement) => {
                    let audience = held
                        .access(self.state())
                        .expect("original Nest")
                        .source_audience(id.deck(), qualification, replacement.audience)?;
                    let pair = replacement
                        .check_prepared(held, audience)
                        .map_err(Error::Cell)?;
                    if !pair.matches_scope(id.deck(), qualification.id()) {
                        return Err(Error::Scope);
                    }
                    let (adopted, audience) = replacement
                        .accept(held, id.consumer(), audience, &[])
                        .map_err(Error::Cell)?;
                    Some((rights, adopted, audience))
                }
            };
            // The first ownership transfer follows all rejectable checks.
            // Only infallible native custody and logical publication remain.
            if let Some(receiver) = completion {
                receiver
                    .attach(
                        held,
                        ProtectId {
                            view: id,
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
                .view
                .stage
                .begin_protection(Protection {
                    completion,
                    replacement,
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
            Ok::<_, Error>(state.refresh_view(id)?.view.protect_completion(id))
        })??;
        let mut workspace = TurnWorkspace::<{ VIEW_TURNS + 1 }>::new();
        let mut pins = [const { None }; VIEW_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        plan.insert(self.state()).expect("original Nest");
        qualification.plan(&mut plan)?;
        admission.plan(&mut plan)?;
        if let Some((_, receiver)) = completion {
            receiver.plan(&mut plan);
        }
        plan.acquire(mode, |held| {
            let state = held.access(self.state()).expect("original Nest");
            state
                .refresh_view(id)?
                .view
                .check_completion(id, completion)?;
            self.require_deck(held, id.deck())?;
            let (progress, retired) =
                admission.with_refreshed_view(self, held, qualification, |edit, cell| {
                    if edit.view.phase() != ViewPhase::Protecting {
                        return Ok((ViewProgress::Pending, None));
                    }
                    let (physical, rights, finish_native) = check(&edit)?;
                    let retired = edit.view.apply_protection(cell, id, physical, rights)?;
                    finish_native();
                    Ok((ViewProgress::Active, retired))
                })?;
            if let Some(original) = retired {
                assert_eq!(progress, ViewProgress::Active);
                original.finish(held);
            }
            if progress == ViewProgress::Active
                && let Some((ticket, receiver)) = completion
            {
                receiver.complete(held, ProtectOutcome::Applied(ticket));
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
        cell: &mut material::CellTurn<'_>,
        id: ViewId,
        physical: PhysicalRange,
        rights: Rights,
    ) -> Result<Option<grip::Access>, Error> {
        if self.phase() != ViewPhase::Protecting {
            return Err(Error::State);
        }
        let (next, target) = self.stage.protection(self.revision).ok_or(Error::State)?;
        if rights != target.rights() {
            return Err(Error::Cell(material::Error::Access));
        }
        match target.replacement() {
            None => self
                .access
                .narrow(cell, id.consumer(), physical)
                .map_err(Error::Cell)?,
            Some(replacement) => {
                let permitted = self
                    .access
                    .check_replacement(cell, id.consumer(), replacement, physical)
                    .map_err(Error::Cell)?;
                if permitted != rights {
                    return Err(Error::Cell(material::Error::Access));
                }
            }
        }
        let replacement = self.stage.complete_protection().replacement;
        let retired = replacement.map(|(_, access, audience)| {
            self.audience = audience;
            core::mem::replace(&mut self.access, access)
        });
        self.revision = next;
        self.rights = rights;
        Ok(retired)
    }
}

// Narrowing always retains the original use and targets READ. A widening
// retains the new physical use with its admitted write or execute rights.
// The original revision is immutable until the target is consumed.
pub(super) struct Protection {
    pub(super) completion: Option<&'static ProtectCompletion>,
    replacement: Option<(Rights, grip::Access, grip::Audience<2>)>,
}

impl Protection {
    pub(super) fn position(&self, current: grip::Id) -> Option<(Rights, Key<()>)> {
        self.replacement.as_ref().map(|(rights, access, _)| {
            let position = current
                .cell()
                .position(access.id())
                .expect("same original Cell");
            (*rights, position)
        })
    }

    pub(super) fn rights(&self) -> Rights {
        self.replacement
            .as_ref()
            .map_or(Rights::READ, |(rights, _, _)| *rights)
    }

    pub(super) fn audience(&self) -> Option<grip::Audience<2>> {
        self.replacement.as_ref().map(|(_, _, audience)| *audience)
    }

    pub(super) fn into_replacement(self) -> Option<grip::Access> {
        self.replacement.map(|(_, access, _)| access)
    }

    pub(super) fn replacement(&self) -> Option<&grip::Access> {
        self.replacement.as_ref().map(|(_, access, _)| access)
    }
}
