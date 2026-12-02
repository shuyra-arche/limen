//! A first, source-specific device view in the ordinary Nest address index.
use super::{DeviceAccess, DeviceWork, Material, Projection, ProjectionPhase};
use crate::basis::{
    cell::{AccessId, AccessPreparation, Audience, Rights},
    nest::{
        AssociationId, ContextPermit, Error, NestManagement, NestWorker, ProjectionId,
        RequesterSlot, mapping::Placement,
    },
    pend::{HOLDING_TURNS, HoldingAccess},
};
use crate::metal::sync::treaty::{TurnMode, TurnWorkspace};
use limen_treaty::model::{ExternalAddress, NestAddress};

impl<W> NestWorker<'_, '_, W> {
    /// Publish an ordinary address relation and its first native device leaf
    /// together. The stopped source retains its original reservation. Binding
    /// that source is a later operation with its own continuous authorization.
    pub fn map_reserved_device(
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
        let binding = self.locator;
        let context = reservation.context;
        if context.nest() != binding.id() || reservation.source != source.id() {
            return Err(Error::Scope);
        }
        let input = receiver.discover(access).map_err(Error::Cell)?;
        let physical = input.physical();
        let rights = input.rights();
        let native = match rights {
            Rights::READ => DeviceAccess::Read,
            Rights::READ_WRITE => DeviceAccess::ReadWrite,
            Rights::WRITE => DeviceAccess::Write,
            _ => return Err(Error::Scope),
        };
        let position = binding.material_position(context)?;
        let slot = self
            .context_material
            .as_mut()
            .and_then(|slots| slots.get_mut(position))
            .and_then(Option::as_mut)
            .ok_or(Error::Gone)?;
        let Material::Device(custody, work) = slot else {
            return Err(Error::Busy);
        };
        let tree = custody.idle().ok_or(Error::Busy)?;
        if work.only().original().is_some() {
            return Err(Error::Busy);
        }
        source.while_reserved(reservation, || {
            crate::metal::memory::mmu::treaty::device::with_root!(tree, |tree| {
                // Source quiescence and the idle original tree exclude any native walker.
                let mut edit = unsafe { tree.edit_idle() };
                let prepared = edit
                    .prepare_page(address, physical, native, mode)
                    .map_err(Error::Table)?;
                let native_range = prepared.range();
                let range = NestAddress::new(native_range.start().get())
                    .range(native_range.length())
                    .expect("checked device interval");
                let mut space = TurnWorkspace::<{ 7 + 2 * HOLDING_TURNS }>::new();
                let mut plan = space.plan();
                plan.insert(binding.state()).expect("original Nest");
                source.qualification().plan(&mut plan)?;
                management.plan(&mut plan).map_err(Error::Pend)?;
                permit.plan(&mut plan).map_err(Error::Pend)?;
                input.plan(&mut plan);
                prepared.plan(&mut plan);
                plan.acquire(mode, |held| {
                    source.qualification().check_open(held)?;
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
                    let (at, view) =
                        state.prepare_mapping(context, Placement::Standalone, range, false)?;
                    let checked = prepared.check(held).map_err(Error::Table)?;
                    let grant = permit
                        .prepare_use(held, view.target())
                        .map_err(Error::Pend)?;
                    let access = input
                        .accept(
                            held,
                            view.consumer(),
                            Audience::reserved_source(reservation),
                        )
                        .map_err(Error::Cell)?;
                    let mut projection = Projection::installing(
                        rights,
                        access,
                        Some(grant.publish(held)),
                        crate::metal::identity::treaty::Slot::new(0),
                    );
                    projection.phase = ProjectionPhase::Active;
                    let leaf = unsafe { checked.publish(held) };
                    work.only_mut().publish(
                        view,
                        DeviceWork {
                            range: native_range,
                            physical,
                            rights,
                            leaf: Some(leaf),
                        },
                    );
                    let state = held.access(binding.state()).expect("original Nest");
                    state.publish_mapping(
                        at,
                        view,
                        Placement::Standalone,
                        range,
                        input.region(),
                        projection,
                        None,
                    );
                    Ok(view)
                })?
            })
        })
    }
}
