//! Admit a new access revision and retain both old and replacement access until native settlement.
use super::*;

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
            .begin_protect::<{ 8 + 2 * MAX_DEPTH }>(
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
            .begin_protect::<{ 9 + 2 * MAX_DEPTH }>(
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
}

impl Editor<'_, '_, '_> {
    pub(in crate::basis::nest) fn protect_selected(
        &mut self,
        request: ProtectRequest,
        replacement: Option<(&'static AccessPreparation, AccessId)>,
        mode: TurnMode,
    ) -> Result<u64, Error> {
        self.begin_protect::<{ 9 + 2 * MAX_DEPTH + HOLDING_TURNS }>(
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
        let qualification = binding.qualification()?;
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
        qualification.plan(&mut plan)?;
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
            qualification.check_open(held)?;
            if let Some(permit) = operation
                && !permit
                    .resolve(held)
                    .map_err(Error::Pend)?
                    .admits_protect(id.context())
            {
                return Err(Error::Scope);
            }
            if let Some(r) = recovery {
                if !binding
                    .nest
                    .recovery_content(id.mapping(), r.source, held)?
                {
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
            let (next, ticket, protection) = {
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
                let ticket = original.projection.ticket(id)?;
                let translation = self.work.effect(ticket)?;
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
                (next, ticket, protection)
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
            self.work
                .lease(ticket)
                .expect("preflighted original effect");
            self.work
                .active
                .as_mut()
                .expect("original effect lease")
                .translation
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
}
