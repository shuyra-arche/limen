//! Sole logical settlement of an original view and its physical access obligations.
use super::{Projection, ProjectionId, ProjectionPhase, ProjectionProgress};
use crate::{
    basis::{
        cell::{self, Rights},
        nest::{
            ContextPermit, Error, MappingRetired, Nest, NestLocator, ProjectionRetired,
            ProjectionRetirement, ProtectOutcome,
        },
        pend::{HOLDING_PINS, HOLDING_TURNS, HoldingAccess},
    },
    metal::{
        identity::treaty::Slot,
        sync::treaty::{TurnMode, TurnWorkspace},
    },
};
use core::ptr;
use limen_treaty::model::{NestRange, PhysicalRange};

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
                let retirement = state.address.mappings.original(mapping_id)?.retirement;
                let view = state.refresh_view(id)?.projection;
                Ok::<_, Error>((
                    view.current.access.slot(),
                    retirement,
                    view.retirement,
                    view.protect_completion(id),
                    state.projection_grants(id)?,
                ))
            })??;
        let mut workspace = TurnWorkspace::<13>::new();
        let mut pins = [const { None }; 4];
        let mut plan = workspace.plan_with_pins(&mut pins);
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
            grant.plan_retirement(&mut plan).map_err(Error::Pend)?;
        }
        plan.acquire(mode, |held| {
            let state = held.access(binding.state()).expect("original Nest");
            let mapping = state.address.mappings.original(mapping_id)?;
            if mapping.retirement.map(ptr::from_ref) != retirement.map(ptr::from_ref) {
                return Err(Error::Busy);
            }
            let last = mapping.views.counts().1 == 1;
            if state.projection_grants(id)? != grants {
                return Err(Error::Busy);
            }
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
            for grant in grants.into_iter().flatten() {
                if !grant.registered(held).map_err(Error::Pend)? {
                    return Err(Error::State);
                }
            }
            let (state, mut cell) = slot.together(held, binding.state());
            let view = state.refresh_view(id)?;
            finish(view.projection, &mut cell)?;
            // Keep the original accepted registrations until their edges settle.
            for grant in grants.into_iter().flatten() {
                grant
                    .unregister(held)
                    .expect("original Projection registration");
            }
            let state = held.access(binding.state()).expect("original Nest");
            state.unlink_projection(id);
            if last {
                state.settle_mapping_origin(mapping_id);
                state.address.mappings.settle(mapping_id);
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
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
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

    /// Observe one original projection independently of its siblings and Mapping.
    pub fn observe_projection_retirement(
        &'static self,
        id: ProjectionId,
        revision: u64,
        receiver: &'static ProjectionRetirement,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let binding = NestLocator::new(self, id.mapping().nest());
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state()).expect("original Nest");
        receiver.plan(&mut plan);
        plan.acquire(mode, |held| {
            let state = held.access(binding.state()).expect("original Nest");
            state.record(binding.id())?;
            let projection = state.refresh_view(id)?.projection;
            if projection.revision() != revision {
                return Err(Error::Scope);
            }
            if projection
                .retirement
                .is_some_and(|original| !ptr::eq(original, receiver))
            {
                return Err(Error::Busy);
            }
            receiver.attach(held, id, revision)?;
            held.access(binding.state())
                .expect("original Nest")
                .refresh_view(id)
                .expect("validated original Projection")
                .projection
                .retirement = Some(receiver);
            Ok(())
        })?
    }
}
