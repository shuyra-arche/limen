//! A first, source-specific device view in the ordinary Nest address index.
use super::{DeviceAccess, DeviceWork, Material, Projection, ProjectionPhase};
use crate::basis::{
    cell::{AccessId, AccessPreparation, Audience, Rights},
    nest::{
        ContextPermit, DeviceNest, Error, MappingId, NestManagement, Phase, RequesterReservation,
        RequesterSlot,
        mapping::{Mapping, Placement},
    },
    pend::{HOLDING_TURNS, HoldingAccess},
};
use crate::metal::sync::treaty::{TurnMode, TurnWorkspace};
use limen_treaty::model::{ExternalAddress, InternalAddress};

impl DeviceNest {
    /// Publish an ordinary address relation and its first native device leaf
    /// together. The stopped source retains its original reservation. Binding
    /// that source is a later operation with its own continuous authorization.
    pub fn map_reserved_device(
        &mut self,
        management: HoldingAccess<NestManagement>,
        permit: HoldingAccess<ContextPermit>,
        source: &'static RequesterSlot,
        reservation: RequesterReservation,
        address: ExternalAddress,
        receiver: &'static AccessPreparation,
        access: AccessId,
        mode: TurnMode,
    ) -> Result<MappingId, Error> {
        let binding = self.binding;
        let context = binding.context();
        if reservation.context != context || reservation.source != source.id() {
            return Err(Error::Scope);
        }
        let input = receiver.discover(access).map_err(Error::Cell)?;
        let physical = input.physical();
        if physical.length().get() != 4096 || !physical.start().get().is_multiple_of(4096) {
            return Err(Error::Scope);
        }
        let rights = input.rights();
        let native = match rights {
            Rights::READ => DeviceAccess::Read,
            Rights::READ_WRITE => DeviceAccess::ReadWrite,
            Rights::WRITE => DeviceAccess::Write,
            _ => return Err(Error::Scope),
        };
        let range = InternalAddress::new(address.get())
            .range(physical.length())
            .ok_or(Error::Scope)?;
        let key = context.directory_position().ok_or(Error::Scope)?;
        let slot = self
            .context_material
            .as_mut()
            .and_then(|slots| slots.get_mut(key.slot().index()))
            .and_then(Option::as_mut)
            .ok_or(Error::Gone)?;
        let Material::Device(tree, work) = slot else {
            return Err(Error::Busy);
        };
        if work.is_some() {
            return Err(Error::Busy);
        }
        source.while_reserved(reservation, || {
            crate::metal::memory::mmu::external::usage::controller::with_root!(tree, |tree| {
                // Source quiescence and the idle original tree exclude any native walker.
                let mut edit = unsafe { tree.edit_idle() };
                let prepared = edit
                    .prepare_page(address, physical.start(), native, mode)
                    .map_err(Error::Table)?;
                let mut space = TurnWorkspace::<{ 6 + 2 * HOLDING_TURNS }>::new();
                let mut plan = space.plan();
                plan.insert(binding.state()).expect("original Nest");
                management.plan(&mut plan).map_err(Error::Pend)?;
                permit.plan(&mut plan).map_err(Error::Pend)?;
                input.plan(&mut plan);
                prepared.plan(&mut plan);
                plan.acquire(mode, |held| {
                    if !management
                        .resolve(held)
                        .map_err(Error::Pend)?
                        .owns(context.nest())
                        || !permit
                            .resolve(held)
                            .map_err(Error::Pend)?
                            .admits_project(context)
                    {
                        return Err(Error::Scope);
                    }
                    let state = held.access(binding.state()).expect("original Nest");
                    if state.context_phase(context)? != Phase::Open {
                        return Err(Error::Shut);
                    }
                    state.allows_new_effect(range)?;
                    Placement::Standalone.check(state, context.nest(), range)?;
                    let (at, id) = state.mappings.prepare(context, range, &state.views)?;
                    let view = id.projection();
                    let checked = prepared.check(held).map_err(Error::Table)?;
                    let grant = permit
                        .prepare_use(held, view.target())
                        .map_err(Error::Pend)?;
                    let access = input
                        .accept(held, view.consumer(), Audience::Reserved(reservation))
                        .map_err(Error::Cell)?;
                    let mut projection =
                        Projection::installing(rights, access, Some(grant.publish(held)), None);
                    projection.phase = ProjectionPhase::Active;
                    let leaf = unsafe { checked.publish(held) };
                    *work = Some(DeviceWork {
                        id: view,
                        range,
                        physical,
                        rights,
                        leaf: Some(leaf),
                    });
                    let state = held.access(binding.state()).expect("original Nest");
                    state.mappings.publish(
                        at,
                        Mapping {
                            id,
                            target: input.region(),
                            placement: Placement::Standalone,
                            range,
                            first_view: None,
                            explicitly_closed: false,
                            not_removing: 0,
                            retained: 0,
                            retirement: None,
                        },
                    );
                    state.publish_view(view, projection, None);
                    Ok(id)
                })?
            })
        })
    }
}
