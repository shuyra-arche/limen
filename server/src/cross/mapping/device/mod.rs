//! Native descriptor admission and retirement for independently retained device trees.
mod map;

use crate::basis::{
    cell::{AccessId, AccessPreparation, Rights},
    nest::{
        AssociationId, ContextId, ContextPermit, Error, MappingId, NestWorker, ProjectRequest,
        ProjectionId, ProjectionPhase, ProjectionProgress, Qualification, RequesterSlot,
        RequesterSlotId, State,
        mapping::{DeviceWork, ProjectPosition, Projection, RequesterAudience},
    },
    pend::{HOLDING_TURNS, HoldingAccess, MAX_DEPTH},
};
use crate::metal::{
    memory::mmu::external::table::DeviceAccess,
    sync::treaty::{TurnMode, TurnWorkspace},
};
use limen_treaty::model::{ExternalAddress, NestAddress};

fn device_effect_slot() -> Option<crate::metal::identity::treaty::Slot> {
    crate::metal::identity::treaty::Slot::new(0)
}

fn device_project_position(
    state: &mut State,
    request: ProjectRequest,
) -> Result<ProjectPosition, Error> {
    let position = state.project_position(request)?;
    if state.has_recoverable_contents(position.0.placement)? {
        return Err(Error::Scope);
    }
    Ok(position)
}

impl<W> NestWorker<'_, '_, W> {
    /// Project one page of an existing ordinary Mapping. The closed physical
    /// audience and the Context grant join the original Nest, target Cell,
    /// descriptor and any Span branch before publication. A subsequent
    /// projected bind independently checks all those gates and the source.
    pub fn project_qualified_device(
        &mut self,
        mapping: MappingId,
        context: ContextId,
        permit: HoldingAccess<ContextPermit>,
        qualification: &'static Qualification,
        receiver: &'static AccessPreparation,
        access: AccessId,
        mode: TurnMode,
    ) -> Result<ProjectionId, Error> {
        self.project_device_audience(
            mapping,
            context,
            permit,
            qualification,
            RequesterAudience::qualified(context, qualification.id()),
            receiver,
            access,
            mode,
        )
    }

    /// Select one original physical isolation group.
    pub fn project_device(
        &mut self,
        mapping: MappingId,
        context: ContextId,
        permit: HoldingAccess<ContextPermit>,
        source: &'static RequesterSlot,
        receiver: &'static AccessPreparation,
        access: AccessId,
        mode: TurnMode,
    ) -> Result<ProjectionId, Error> {
        source.while_admitting(|| {
            self.project_device_audience(
                mapping,
                context,
                permit,
                source.qualification(),
                RequesterAudience::slot(context, source.id()),
                receiver,
                access,
                mode,
            )
        })
    }

    /// The original prepaid association must stay current through publication.
    pub fn project_reserved_device(
        &mut self,
        mapping: MappingId,
        context: ContextId,
        permit: HoldingAccess<ContextPermit>,
        source: &'static RequesterSlot,
        reservation: AssociationId,
        receiver: &'static AccessPreparation,
        access: AccessId,
        mode: TurnMode,
    ) -> Result<ProjectionId, Error> {
        if reservation.source() != source.id() || reservation.context() != context {
            return Err(Error::Scope);
        }
        source.while_reserved(reservation, || {
            self.project_device_audience(
                mapping,
                context,
                permit,
                source.qualification(),
                RequesterAudience::association(reservation),
                receiver,
                access,
                mode,
            )
        })
    }

    fn project_device_audience(
        &mut self,
        mapping: MappingId,
        context: ContextId,
        permit: HoldingAccess<ContextPermit>,
        qualification: &'static Qualification,
        audience: RequesterAudience,
        receiver: &'static AccessPreparation,
        access: AccessId,
        mode: TurnMode,
    ) -> Result<ProjectionId, Error> {
        let binding = self.locator();
        if mapping.nest() != self.id() || context.nest() != self.id() {
            return Err(Error::Scope);
        }
        let input = receiver.discover(access).map_err(Error::Cell)?;
        let native = match input.rights() {
            Rights::READ => DeviceAccess::Read,
            Rights::READ_WRITE => DeviceAccess::ReadWrite,
            Rights::WRITE => DeviceAccess::Write,
            _ => return Err(Error::Scope),
        };
        let request = ProjectRequest {
            mapping,
            context,
            rights: input.rights(),
            permit,
        };
        let (relation, _, span) = binding
            .state()
            .acquire(|state| device_project_position(state, request))??;
        let physical = input.physical();
        if input.region() != relation.target || relation.range.length() != physical.length() {
            return Err(Error::Scope);
        }
        let material = self.device_material(context)?.ok_or(Error::Scope)?;
        let custody = &mut material.native;
        let work = &mut material.effects;
        let tree = custody.idle().ok_or(Error::Scope)?;
        if work.only().original().is_some() {
            return Err(Error::Capacity);
        }
        crate::metal::memory::mmu::treaty::device::with_root!(tree, |tree| {
            // Exclusive idle custody excludes old uses, installations and table edits.
            let mut edit = unsafe { tree.edit_idle() };
            let prepared = edit
                .prepare_page(
                    ExternalAddress::new(relation.range.start().get()),
                    physical,
                    native,
                    mode,
                )
                .map_err(Error::Table)?;
            let native_range = prepared.range();
            let mut workspace = TurnWorkspace::<{ 7 + HOLDING_TURNS + MAX_DEPTH }>::new();
            let mut plan = workspace.plan();
            plan.insert(binding.state()).expect("original Nest");
            qualification.plan(&mut plan)?;
            permit.plan(&mut plan).map_err(Error::Pend)?;
            input.plan(&mut plan);
            prepared.plan(&mut plan);
            if let Some(span) = span {
                span.plan_admission(&mut plan).map_err(Error::Pend)?;
            }
            plan.acquire(mode, |held| {
                qualification.check_open(held)?;
                if !permit
                    .resolve(held)
                    .map_err(Error::Pend)?
                    .admits_project(context)
                {
                    return Err(Error::Scope);
                }
                let state = held.access(binding.state()).expect("original Nest");
                let (current, id, current_span) = device_project_position(state, request)?;
                if current != relation || current_span != span {
                    return Err(Error::Busy);
                }
                let checked = prepared.check(held).map_err(Error::Table)?;
                let (mut projection, span_registration) = Projection::adopt_requester(
                    &input,
                    id,
                    audience,
                    permit,
                    span,
                    device_effect_slot(),
                    held,
                )?;
                // No writer or walker can intervene. The original data Cell and
                // the table page are both retained in this same publication Turn.
                let leaf = unsafe { checked.publish(held) };
                work.only_mut().publish(
                    id,
                    DeviceWork {
                        qualification,
                        range: native_range,
                        physical,
                        rights: input.rights(),
                        leaf: Some(leaf),
                    },
                );
                projection.activate();
                held.access(binding.state())
                    .expect("original Nest")
                    .link_projection(id, projection, span_registration);
                Ok(id)
            })?
        })
    }

    /// Inspect the closed physical audience for this original device view.
    pub fn device_projection_requester(&self, id: ProjectionId) -> Result<RequesterSlotId, Error> {
        if id.mapping().nest() != self.id() {
            return Err(Error::Scope);
        }
        self.locator()
            .state()
            .acquire(|state| state.projection_requester(id))?
    }

    /// Check continuous admission or remove the original offline descriptor
    /// and settle just its physical access. Partial retirement stays in the
    /// original Context position until the final joint settlement succeeds.
    pub fn advance_device_projection(
        &mut self,
        id: ProjectionId,
        mode: TurnMode,
    ) -> Result<ProjectionProgress, Error> {
        let binding = self.locator();
        if id.mapping().nest() != self.id() {
            return Err(Error::Scope);
        }
        let material = self.device_material(id.context())?.ok_or(Error::Scope)?;
        let custody = &mut material.native;
        let effects = &mut material.effects;
        let position = effects.only_mut();
        if position.original() != Some(id) {
            return Err(Error::Gone);
        }
        let qualification = position.retained(id)?.qualification;
        if custody.bound().is_some() {
            let active = binding.with_projection_gates(id, qualification, mode, |view, _| {
                if view.projection.effect_slot() != device_effect_slot() {
                    return Err(Error::State);
                }
                Ok(view.projection.phase() == ProjectionPhase::Active)
            })?;
            return Ok(if active {
                ProjectionProgress::Active
            } else {
                ProjectionProgress::Pending
            });
        }
        let tree = custody.idle().ok_or(Error::Scope)?;
        let phase = binding.with_projection_gates(id, qualification, mode, |view, _| {
            if view.projection.effect_slot() != device_effect_slot() {
                return Err(Error::State);
            }
            Ok(view.projection.phase())
        })?;
        match phase {
            ProjectionPhase::Active => return Ok(ProjectionProgress::Active),
            ProjectionPhase::Removing => {}
            _ => return Err(Error::State),
        }
        let work = position.lease(id)?;
        if let Some(leaf) = work.leaf.take() {
            if let Err((original, error)) =
                crate::metal::memory::mmu::treaty::device::with_root!(tree, |tree| {
                    unsafe { tree.edit_idle() }.unmap_page(leaf, mode)
                })
            {
                work.leaf = Some(original);
                position.finish(id, true);
                return Err(Error::Table(error));
            }
        }
        let range = NestAddress::new(work.range.start().get())
            .range(work.range.length())
            .expect("validated device range");
        let result = binding.settle_device_projection(id, range, work.physical, work.rights, mode);
        position.finish(id, result.is_err());
        result
    }
}
