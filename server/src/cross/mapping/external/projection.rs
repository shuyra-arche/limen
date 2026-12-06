//! Native descriptor admission and retirement for independently retained device trees.
use super::{Custody, RequesterSlot};
use crate::cross::mapping::effect::EffectTicket;

use crate::basis::{
    cell::{AccessId, AccessPreparation, Rights},
    nest::{
        AssociationId, ContextId, ContextPermit, ContextRef, CustodyPosition, Error, MappingId,
        NestManagement, Placement, ProjectRequest, ProjectionId, ProjectionPhase,
        ProjectionProgress, Qualification, RequesterSlotId, State,
        projection::{ProjectPosition, RequesterAudience},
    },
    pend::{CHAIN_TURNS, HOLDING_PINS, HOLDING_TURNS, HoldingAccess},
};
use crate::metal::{
    memory::mmu::external::table::LeafAccess,
    sync::treaty::{TurnMode, TurnWorkspace},
};
use limen_treaty::model::{ExternalAddress, NestAddress};

fn effect_slot() -> Option<crate::metal::identity::treaty::Slot> {
    crate::metal::identity::treaty::Slot::new(0)
}

fn project_position(state: &mut State, request: ProjectRequest) -> Result<ProjectPosition, Error> {
    let position = state.project_position(request)?;
    if state.has_recoverable_contents(position.0.placement)? {
        return Err(Error::Scope);
    }
    Ok(position)
}

impl Custody {
    /// Project one page of an existing ordinary Mapping. The closed physical
    /// audience and the Context grant join the original Nest, target Cell,
    /// descriptor and any Span branch before publication. A subsequent
    /// projected bind independently checks all those gates and the source.
    pub fn project_qualified(
        &mut self,
        mapping: MappingId,
        context: ContextId,
        permit: HoldingAccess<ContextPermit>,
        qualification: &'static Qualification,
        receiver: &'static AccessPreparation,
        access: AccessId,
        mode: TurnMode,
    ) -> Result<ProjectionId, Error> {
        self.project_audience(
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
    pub fn project(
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
            self.project_audience(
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
    pub fn project_reserved(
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
            self.project_audience(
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

    fn project_audience(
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
        let input = receiver.discover_access(access).map_err(Error::Cell)?;
        let native = match input.rights() {
            Rights::READ => LeafAccess::Read,
            Rights::READ_WRITE => LeafAccess::ReadWrite,
            Rights::WRITE => LeafAccess::Write,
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
            .acquire(|state| project_position(state, request))??;
        let physical = input.physical();
        if input.region() != relation.target || relation.range.length() != physical.length() {
            return Err(Error::Scope);
        }
        if context != self.context() {
            return Err(Error::Scope);
        }
        let local = self.position();
        let custody_position = CustodyPosition::new(context, local);
        let material = &mut self.payload;
        let custody = &mut material.native;
        let work = &mut material.effects;
        let tree = custody.idle().ok_or(Error::Scope)?;
        if work.only().original().is_some() {
            return Err(Error::Capacity);
        }
        let mut effect = Some(work.borrow().prepare(access.consumer::<Work>().0)?);
        // The macro's match arms share this scope; retain every early error for
        // cancellation of the original prepared effect below.
        let result = (|| {
            crate::metal::memory::mmu::treaty::external::with_root!(tree, |tree| {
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
                let mut workspace = TurnWorkspace::<{ 7 + 2 * HOLDING_TURNS + CHAIN_TURNS }>::new();
                let mut pins = [const { None }; 3 * HOLDING_PINS];
                let mut plan = workspace.plan_with_pins(&mut pins);
                plan.insert(binding.state()).expect("original Nest");
                qualification.plan(&mut plan)?;
                permit.plan(&mut plan).map_err(Error::Pend)?;
                input.plan_access(&mut plan).map_err(Error::Cell)?;
                prepared.plan(&mut plan);
                if let Some(span) = span {
                    span.plan_admission(&mut plan).map_err(Error::Pend)?;
                }
                plan.acquire(mode, |held| {
                    crate::cross::mapping::projection::publish_project(
                        ContextRef::candidate(binding.slot, context),
                        request,
                        relation,
                        &input,
                        qualification,
                        Some(audience),
                        span,
                        custody_position,
                        effect_slot(),
                        held,
                        |held| prepared.check(held).map_err(Error::Table),
                        |checked, id, projection, held| {
                            // The original idle tree excludes every native walker.
                            let leaf = unsafe { checked.publish(held) };
                            work.borrow().publish(
                                effect.take().expect("original leaf preparation"),
                                id,
                                Work {
                                    qualification,
                                    range: native_range,
                                    physical,
                                    rights: input.rights(),
                                    leaf: Some(leaf),
                                },
                            );
                            projection.activate();
                        },
                    )
                })?
            })
        })();
        if result.is_err() {
            work.borrow()
                .cancel(effect.expect("rejected leaf preparation"));
        }
        result
    }

    /// Inspect the closed physical audience for this original device view.
    pub fn projection_requester(&self, id: ProjectionId) -> Result<RequesterSlotId, Error> {
        if id.context() != self.context() {
            return Err(Error::Scope);
        }
        self.locator().state().acquire(|state| {
            self.check(state)?;
            state.projection_requester(id)
        })?
    }

    /// Check continuous admission or remove the original offline descriptor
    /// and settle just its physical access. Partial retirement stays in the
    /// original Context position until the final joint settlement succeeds.
    pub fn advance_projection(
        &mut self,
        id: ProjectionId,
        mode: TurnMode,
    ) -> Result<ProjectionProgress, Error> {
        let binding = self.locator();
        if id.mapping().nest() != self.id() {
            return Err(Error::Scope);
        }
        if id.context() != self.context() {
            return Err(Error::Scope);
        }
        let material = &mut self.payload;
        let custody = &mut material.native;
        let effects = &mut material.effects;
        let position = effects.only();
        if position.original() != Some(id) {
            return Err(Error::Gone);
        }
        let qualification = position.retained(id)?.qualification;
        if custody.bound().is_some() {
            let active = binding.with_projection_gates(id, qualification, mode, |view, _| {
                if view.projection.effect_slot() != effect_slot() {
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
            if view.projection.effect_slot() != effect_slot() {
                return Err(Error::State);
            }
            Ok(view.projection.phase())
        })?;
        match phase {
            ProjectionPhase::Active => return Ok(ProjectionProgress::Active),
            ProjectionPhase::Removing => {}
            _ => return Err(Error::State),
        }
        let ticket = EffectTicket {
            slot: effect_slot().expect("external leaf position"),
            projection: id,
        };
        let mut storage = effects.borrow();
        let mut lease = storage.lease(ticket)?;
        if let Some(leaf) = lease.native_mut().leaf.take() {
            if let Err((original, error)) =
                crate::metal::memory::mmu::treaty::external::with_root!(tree, |tree| {
                    unsafe { tree.edit_idle() }.unmap_page(leaf, mode)
                })
            {
                lease.native_mut().leaf = Some(original);
                storage.return_lease(lease);
                return Err(Error::Table(error));
            }
        }
        let work = lease.native();
        let range = NestAddress::new(work.range.start().get())
            .range(work.range.length())
            .expect("validated device range");
        let result =
            binding.settle_projection(id, range, effect_slot(), work.physical, work.rights, mode);
        if result.is_ok() {
            storage.settle(lease);
        } else {
            storage.return_lease(lease);
        }
        result
    }
}

/// One original external leaf and the qualification under which it was admitted.
pub(crate) struct Work {
    pub(crate) qualification: &'static Qualification,
    pub(crate) range: limen_treaty::model::ExternalRange,
    pub(crate) physical: limen_treaty::model::PhysicalRange,
    pub(crate) rights: Rights,
    pub(crate) leaf: Option<crate::metal::memory::mmu::external::usage::Leaf>,
}

impl Custody {
    /// Publish an ordinary address relation and its first native device leaf
    /// together. The stopped source retains its original reservation. Binding
    /// that source is a later operation with its own continuous authorization.
    pub fn map_reserved(
        &mut self,
        management: HoldingAccess<NestManagement>,
        permit: HoldingAccess<ContextPermit>,
        source: &'static RequesterSlot,
        reservation: AssociationId,
        address: ExternalAddress,
        receiver: &'static AccessPreparation,
        access: AccessId,
        mode: TurnMode,
    ) -> Result<ProjectionId, Error> {
        let binding = self.locator();
        let context = reservation.context();
        if context.nest() != binding.id() || reservation.source() != source.id() {
            return Err(Error::Scope);
        }
        let input = receiver.discover_access(access).map_err(Error::Cell)?;
        let physical = input.physical();
        let rights = input.rights();
        let native = match rights {
            Rights::READ => LeafAccess::Read,
            Rights::READ_WRITE => LeafAccess::ReadWrite,
            Rights::WRITE => LeafAccess::Write,
            _ => return Err(Error::Scope),
        };
        if context != self.context() {
            return Err(Error::Scope);
        }
        let local = self.position();
        let custody_position = CustodyPosition::new(context, local);
        let material = &mut self.payload;
        let custody = &mut material.native;
        let work = &mut material.effects;
        let tree = custody.idle().ok_or(Error::Busy)?;
        if work.only().original().is_some() {
            return Err(Error::Busy);
        }
        let mut effect = Some(work.borrow().prepare(access.consumer::<Work>().0)?);
        let result = source.while_reserved(reservation, || {
            crate::metal::memory::mmu::treaty::external::with_root!(tree, |tree| {
                // Source quiescence and the idle original tree exclude any native walker.
                let mut edit = unsafe { tree.edit_idle() };
                let prepared = edit
                    .prepare_page(address, physical, native, mode)
                    .map_err(Error::Table)?;
                let native_range = prepared.range();
                let range = NestAddress::new(native_range.start().get())
                    .range(native_range.length())
                    .expect("checked device interval");
                let mut space = TurnWorkspace::<{ 7 + 3 * HOLDING_TURNS }>::new();
                let mut pins = [const { None }; 3 * HOLDING_PINS];
                let mut plan = space.plan_with_pins(&mut pins);
                plan.insert(binding.state()).expect("original Nest");
                source.qualification().plan(&mut plan)?;
                management.plan(&mut plan).map_err(Error::Pend)?;
                permit.plan(&mut plan).map_err(Error::Pend)?;
                input.plan_access(&mut plan).map_err(Error::Cell)?;
                prepared.plan(&mut plan);
                plan.acquire(mode, |held| {
                    source.qualification().check_open(held)?;
                    if !management
                        .resolve(held)
                        .map_err(Error::Pend)?
                        .owns(context.nest())
                    {
                        return Err(Error::Scope);
                    }
                    crate::cross::mapping::projection::publish_map(
                        ContextRef::candidate(binding.slot, context),
                        Placement::Standalone,
                        range,
                        &input,
                        source.qualification(),
                        Some(RequesterAudience::association(reservation)),
                        Some(permit),
                        None,
                        custody_position,
                        effect_slot(),
                        false,
                        held,
                        |held| prepared.check(held).map_err(Error::Table),
                        |checked, id, projection, held| {
                            let leaf = unsafe { checked.publish(held) };
                            work.borrow().publish(
                                effect.take().expect("original leaf preparation"),
                                id,
                                Work {
                                    qualification: source.qualification(),
                                    range: native_range,
                                    physical,
                                    rights,
                                    leaf: Some(leaf),
                                },
                            );
                            projection.activate();
                        },
                    )
                })?
            })
        });
        if result.is_err() {
            work.borrow()
                .cancel(effect.expect("rejected leaf preparation"));
        }
        result
    }
}
