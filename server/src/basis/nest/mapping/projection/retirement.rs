//! Sole logical settlement of an original view and its physical access obligations.
use super::*;
use crate::basis::nest::{
    MappingRetired, MappingRetirement, ProjectionRetired, ProjectionRetirement,
};
use limen_treaty::model::PhysicalRange;

impl NestLocator {
    pub(crate) fn settle_projection(
        self,
        id: ProjectionId,
        range: NestRange,
        effect: Option<Slot>,
        physical: PhysicalRange,
        rights: Rights,
        mode: TurnMode,
    ) -> Result<ProjectionProgress, Error> {
        self.complete_projection_removal(id, range, mode, |projection, cell| {
            if projection.effect_slot() != effect {
                return Err(Error::State);
            }
            projection
                .current
                .access
                .finish_locked(
                    cell,
                    id.consumer(),
                    physical,
                    rights,
                    projection.target().and_then(|target| target.replacement()),
                )
                .map_err(Error::Cell)
        })
    }
    fn complete_projection_removal(
        self,
        id: ProjectionId,
        range: NestRange,
        mode: TurnMode,
        finish: impl FnOnce(&Projection, &mut cell::CellTurn<'_>) -> Result<(), Error>,
    ) -> Result<ProjectionProgress, Error> {
        let binding = self;
        let mapping_id = id.mapping();
        let (slot, retirement, projection_retirement, protect_result, grants) =
            binding.state().acquire(|state| {
                let retirement = state.mappings.original(mapping_id)?.retirement;
                let view = state.refresh_view(id)?.projection;
                Ok::<_, Error>((
                    view.current.access.slot(),
                    retirement,
                    view.retirement,
                    view.protect_completion(id),
                    state.projection_grants(id)?,
                ))
            })??;
        let mut workspace = TurnWorkspace::<7>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state()).expect("original Nest");
        slot.plan(&mut plan);
        if let Some(receiver) = retirement {
            receiver.plan(&mut plan);
        }
        if let Some(receiver) = projection_retirement {
            receiver.plan(&mut plan);
        }
        if let Some((_, receiver)) = protect_result {
            receiver.plan(&mut plan);
        }
        for grant in grants.into_iter().flatten() {
            grant.plan_branch(&mut plan);
        }
        plan.acquire(mode, |held| {
            let state = held.access(binding.state()).expect("original Nest");
            let mapping = state.mappings.original(mapping_id)?;
            if mapping.retirement.map(ptr::from_ref) != retirement.map(ptr::from_ref) {
                return Err(Error::Busy);
            }
            let last = mapping.views.counts().1 == 1;
            let custody = state.custody_position(id.context())?;
            let view = state.refresh_view(id)?;
            if custody != Some(view.projection.effect_position().custody)
                || view.projection.effect_position().projection != id
            {
                return Err(Error::Scope);
            }
            if view.projection.phase() != ProjectionPhase::Removing || view.range != range {
                return Err(Error::State);
            }
            if view.projection.retirement.map(ptr::from_ref)
                != projection_retirement.map(ptr::from_ref)
            {
                return Err(Error::Busy);
            }
            let key = |(ticket, receiver)| (ticket, ptr::from_ref(receiver));
            if view.projection.protect_completion(id).map(key) != protect_result.map(key) {
                return Err(Error::Busy);
            }
            let mapping_receipt = MappingRetired {
                mapping: mapping_id,
                placement: view.placement,
                range,
            };
            let snapshot = view.projection.observation(view.placement, range);
            if last && let Some(receiver) = retirement {
                receiver.pending(held, mapping_id)?;
            }
            let projection_receipt = projection_retirement
                .map(|receiver| {
                    Ok::<_, Error>(ProjectionRetired {
                        projection: id,
                        observed_revision: receiver.pending(held, id)?,
                        revision: snapshot.revision,
                        target_revision: snapshot.target.map(|(revision, _)| revision),
                        access: snapshot.access,
                        target_access: snapshot.target_access,
                    })
                })
                .transpose()?;
            let (state, mut cell) = slot.together(held, binding.state());
            let view = state.refresh_view(id)?;
            finish(view.projection, &mut cell)?;
            state.unlink_projection(id);
            if last {
                if let Some(record) = state
                    .requests
                    .iter_mut()
                    .find(|e| e.origin.is_some_and(|v| v.0 == mapping_id))
                {
                    record.origin = None;
                }
                state.mappings.settle(mapping_id);
            }
            for grant in grants.into_iter().flatten() {
                grant
                    .unregister(held)
                    .expect("original Projection registration");
            }
            if let Some((ticket, receiver)) = protect_result {
                receiver.complete(held, ticket, ProtectOutcome::Withdrawn(ticket));
            }
            if let Some((receiver, receipt)) = projection_retirement.zip(projection_receipt) {
                receiver.complete(held, id, receipt);
            }
            if last && let Some(receiver) = retirement {
                receiver.complete(held, mapping_id, mapping_receipt);
            }
            Ok(ProjectionProgress::Removed)
        })?
    }
}

use crate::basis::{
    nest::{ContextPermit, Nest, NestManagement},
    pend::{HOLDING_TURNS, HoldingAccess},
};

impl Nest {
    /// Withdraw the original projection at its committed revision. The
    /// original receiver survives its initiating holder and subsequent reuse.
    pub fn unproject_observed(
        &self,
        id: ProjectionId,
        revision: u64,
        permit: HoldingAccess<ContextPermit>,
        receipt: &'static ProjectionRetirement,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let mut workspace = TurnWorkspace::<{ 2 + HOLDING_TURNS }>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.state).expect("Nest owner");
        receipt.plan(&mut plan);
        permit.plan(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            if !permit
                .resolve(held)
                .map_err(Error::Pend)?
                .admits_unproject(id.context())
            {
                return Err(Error::Scope);
            }
            let state = held.access(&self.state).expect("Nest");
            let view = state.refresh_view(id)?.projection;
            if view.current.revision != revision {
                return Err(Error::State);
            }
            if view
                .retirement
                .is_some_and(|original| !ptr::eq(original, receipt))
            {
                return Err(Error::Busy);
            }
            receipt.attach(held, id, revision)?;
            let mut view = held.access(&self.state).expect("Nest").refresh_view(id)?;
            view.projection.retirement = Some(receipt);
            view.remove();
            Ok(())
        })?
    }

    /// Close the original view and attach its one-shot retirement receiver.
    pub fn unmap_observed(
        &self,
        management: HoldingAccess<NestManagement>,
        id: MappingId,
        receipt: &'static MappingRetirement,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let mut ws = TurnWorkspace::<{ 2 + HOLDING_TURNS }>::new();
        let mut plan = ws.plan();
        plan.insert(&self.state).expect("Nest");
        receipt.plan(&mut plan);
        management.plan(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            if !management
                .resolve(held)
                .map_err(Error::Pend)?
                .owns(id.nest())
            {
                return Err(Error::Scope);
            }
            let state = held.access(&self.state).expect("Nest");
            state.record(id.nest())?;
            let record = state.mappings.original(id)?;
            if record.retirement.is_some_and(|r| !ptr::eq(r, receipt)) {
                return Err(Error::Busy);
            }
            receipt.attach(held, id, ())?;
            let state = held.access(&self.state).expect("Nest");
            state
                .mappings
                .original(id)
                .expect("original Mapping")
                .retirement = Some(receipt);
            state.mappings.close(id)?;
            Ok(())
        })?
    }
}
