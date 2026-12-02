//! One closed-audience, ordinary data projection in an idle device tree.
#[path = "device_map.rs"]
mod initial;

use super::super::{
    ContextId, ContextPermit, Error, Material, Qualification, RequesterSlot, RequesterSlotId,
};
use super::{
    MappingId, NestWorker, ProjectRequest, Projection, ProjectionId, ProjectionPhase,
    ProjectionProgress,
};
use crate::basis::{
    cell::{AccessId, AccessPreparation, Audience, Rights},
    pend::{HOLDING_TURNS, HoldingAccess, MAX_DEPTH},
};
use crate::metal::{
    memory::mmu::external::{table::DeviceAccess, usage::DeviceLeaf},
    sync::treaty::{TurnMode, TurnWorkspace},
};
use limen_treaty::model::{ExternalAddress, ExternalRange, PhysicalRange};

pub(in crate::basis::nest) type DeviceEffects = super::effect::EffectStorage<DeviceWork, 1>;

pub(in crate::basis::nest) struct DeviceWork {
    pub(in crate::basis::nest) range: ExternalRange,
    physical: PhysicalRange,
    pub(in crate::basis::nest) rights: Rights,
    leaf: Option<DeviceLeaf>,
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
            Audience::qualified_sources(context, qualification.id()),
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
                Audience::selected_source(context, source.id()),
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
        reservation: super::super::AssociationId,
        receiver: &'static AccessPreparation,
        access: AccessId,
        mode: TurnMode,
    ) -> Result<ProjectionId, Error> {
        if reservation.source != source.id() || reservation.context != context {
            return Err(Error::Scope);
        }
        source.while_reserved(reservation, || {
            self.project_device_audience(
                mapping,
                context,
                permit,
                source.qualification(),
                Audience::reserved_source(reservation),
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
        audience: Audience,
        receiver: &'static AccessPreparation,
        access: AccessId,
        mode: TurnMode,
    ) -> Result<ProjectionId, Error> {
        let binding = self.locator;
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
            .acquire(|state| state.project_position(request, super::Backend::Device))??;
        let physical = input.physical();
        if input.region() != relation.target || relation.range.length() != physical.length() {
            return Err(Error::Scope);
        }
        let position = binding.material_position(context)?;
        let slot = self
            .context_material
            .as_mut()
            .and_then(|slots| slots.get_mut(position))
            .and_then(Option::as_mut)
            .ok_or(Error::Gone)?;
        let Material::Device(custody, work) = slot else {
            return Err(Error::Scope);
        };
        let tree = custody.idle().ok_or(Error::Scope)?;
        if work.only().original().is_some() {
            return Err(Error::Busy);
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
                let (current, id, current_span) =
                    state.project_position(request, super::Backend::Device)?;
                if current != relation || current_span != span {
                    return Err(Error::Busy);
                }
                let checked = prepared.check(held).map_err(Error::Table)?;
                let branch = permit.prepare_use(held, id.target()).map_err(Error::Pend)?;
                let span_use = span
                    .map(|original| original.prepare_use(held, id.target()))
                    .transpose()
                    .map_err(Error::Pend)?;
                let accepted = input
                    .accept(held, id.consumer(), audience)
                    .map_err(Error::Cell)?;
                let authorization = branch.publish(held);
                let span_registration = span_use.map(|branch| branch.publish(held));
                // No writer or walker can intervene. The original data Cell and
                // the table page are both retained in this same publication Turn.
                let leaf = unsafe { checked.publish(held) };
                work.only_mut().publish(
                    id,
                    DeviceWork {
                        range: native_range,
                        physical,
                        rights: input.rights(),
                        leaf: Some(leaf),
                    },
                );
                let mut projection = Projection::installing(
                    input.rights(),
                    accepted,
                    Some(authorization),
                    crate::metal::identity::treaty::Slot::new(0),
                );
                projection.phase = ProjectionPhase::Active;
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
        self.locator.state().acquire(|state| {
            state
                .view(id)?
                .projection
                .access
                .requester(id.context())
                .ok_or(Error::Gone)
        })?
    }

    /// Check continuous admission or remove the original offline descriptor
    /// and settle just its physical access. Partial retirement stays in the
    /// original Context position until the final joint settlement succeeds.
    pub fn advance_device_projection(
        &mut self,
        id: ProjectionId,
        mode: TurnMode,
    ) -> Result<ProjectionProgress, Error> {
        let binding = self.locator;
        if id.mapping().nest() != self.id() {
            return Err(Error::Scope);
        }
        let position = binding.material_position(id.context())?;
        let slot = self
            .context_material
            .as_mut()
            .and_then(|slots| slots.get_mut(position))
            .and_then(Option::as_mut)
            .ok_or(Error::Gone)?;
        let Material::Device(custody, effects) = slot else {
            return Err(Error::Scope);
        };
        let position = effects.only_mut();
        if custody.bound().is_some() {
            if position.original() != Some(id) {
                return Err(Error::Gone);
            }
            let active =
                binding.with_projection_gates(id, mode, super::Backend::Device, |view, _| {
                    if view.projection.ticket(id)?.slot.index() != 0 {
                        return Err(Error::State);
                    }
                    Ok(view.projection.phase == ProjectionPhase::Active)
                })?;
            return Ok(if active {
                ProjectionProgress::Active
            } else {
                ProjectionProgress::Pending
            });
        }
        let tree = custody.idle().ok_or(Error::Scope)?;
        if position.original() != Some(id) {
            return Err(Error::Gone);
        }
        let phase =
            binding.with_projection_gates(id, mode, super::Backend::Device, |view, _| {
                if view.projection.ticket(id)?.slot.index() != 0 {
                    return Err(Error::State);
                }
                Ok(view.projection.phase)
            })?;
        match phase {
            ProjectionPhase::Active => return Ok(ProjectionProgress::Active),
            ProjectionPhase::Removing => {}
            _ => return Err(Error::State),
        }
        let mut work = position.lease(id)?;
        if let Some(leaf) = work.leaf.take() {
            if let Err((original, error)) =
                crate::metal::memory::mmu::treaty::device::with_root!(tree, |tree| {
                    unsafe { tree.edit_idle() }.unmap_page(leaf, mode)
                })
            {
                work.leaf = Some(original);
                position.finish(id, Some(work));
                return Err(Error::Table(error));
            }
        }
        let result = binding.complete_projection_removal(
            id,
            limen_treaty::model::NestAddress::new(work.range.start().get())
                .range(work.range.length())
                .expect("validated device range"),
            mode,
            |view, cell| {
                view.access
                    .finish_locked(cell, id.consumer(), work.physical, work.rights, None)
                    .map_err(Error::Cell)
            },
        );
        let retained = result.is_err().then_some(work);
        position.finish(id, retained);
        result
    }
}
