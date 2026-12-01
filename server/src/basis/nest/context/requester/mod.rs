//! Exclusive admission, bounded DMA and original withdrawal of a PCI source.
mod dma;
mod group;
use super::super::{ProjectionId, RequesterReservation};
use super::{
    ContextId, ContextPermit, ContextRights, Error, LocalNest, Material, Nest, NestId, Phase,
    RequesterSlotId, TurnMode,
};
use crate::metal::identity::treaty::Generation;
use crate::{
    basis::pend::{self, HOLDING_TURNS, HoldingAccess, Registration, UseTarget},
    metal::{
        identity::treaty::Key,
        memory::mmu::external::iommu::{self, Binding, Controller, table::TreeUsePhase},
        platform::{
            description::treaty::devicetree::{DeviceTree, NodeId},
            pci::EcamBusMaster,
        },
        sync::treaty::TurnWorkspace,
    },
};
use core::{cell::RefCell, num::NonZeroUsize, ptr};
pub use dma::{DmaDirection, RequesterDma, RequesterMembers};
pub use group::{RequesterPairObservation, RequesterPeer};

/// The source owner retains both independent controls. The first supported
/// profile dedicates this controller to the slot until it is reclaimed.
pub struct RequesterControl {
    pub controller: Controller<'static>,
    pub function: EcamBusMaster<'static>,
}

impl RequesterControl {
    fn singleton_input(
        &self,
        tree: &DeviceTree<'_>,
        host: NodeId<'_>,
        requester: u16,
    ) -> Result<u32, Error> {
        self.route_input(tree, host, requester, &self.function)
    }

    fn route_input(
        &self,
        tree: &DeviceTree<'_>,
        host: NodeId<'_>,
        requester: u16,
        function: &EcamBusMaster<'_>,
    ) -> Result<u32, Error> {
        let host = tree.node(host).ok_or(Error::Scope)?;
        let route = host
            .pci_singleton_iommu_route(requester)
            .map_err(|_| Error::Scope)?
            .ok_or(Error::Scope)?;
        let config = host
            .pci_ecam_function(requester)
            .map_err(|_| Error::Scope)?;
        let registers = tree
            .node(route.controller)
            .and_then(|node| iommu::registers(node).ok().flatten())
            .ok_or(Error::Scope)?;
        if config != function.physical() || registers != self.controller.registers() {
            return Err(Error::Scope);
        }
        Ok(route.input)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RequesterAssociation {
    pub context: ContextId,
    pub binding: Binding,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RequesterProgress {
    Pending,
    Installed,
    Returned,
}

#[derive(Clone, Copy)]
struct Association {
    reservation: Option<RequesterReservation>,
    original: RequesterAssociation,
    projection: Option<ProjectionId>,
    withdrawing: bool,
    dma_pending: bool,
}

/// The Nest side of the exact stopped association. At most one source
/// occupies this Context, and each continuous bind has its own Pend ordinal.
#[derive(Clone, Copy)]
pub(super) struct Member {
    source: RequesterSlotId,
    grant: Option<Registration>,
    revoking: bool,
}

impl super::super::State {
    pub(in super::super) fn revoke_requester(
        &mut self,
        nest: NestId,
        target: UseTarget,
        grant: Registration,
    ) -> Result<bool, Error> {
        let Some(key) = nest.use_identity::<RequesterAssociation>(target) else {
            return Ok(false);
        };
        let member = self
            .context_record(ContextId::at(
                key.scope(),
                Key::new((), key.slot(), key.generation()),
            ))?
            .requester
            .as_mut()
            .filter(|member| member.grant == Some(grant))
            .ok_or(Error::Scope)?;
        member.revoking = true;
        Ok(true)
    }
}

struct Resident {
    generation: Option<Generation>,
    reservation: Option<RequesterReservation>,
    qualified: bool,
    guarded_nest: Option<NestId>,
    control: RequesterControl,
    dma: Option<&'static mut dyn RequesterDma>,
    peer: Option<group::Peer>,
    input: u32,
    current: Option<Association>,
}

impl Resident {
    fn withdraw_qualification(&mut self) {
        self.qualified = false;
        self.reservation = None;
        if let Some(active) = self.current.as_mut() {
            active.withdrawing = true;
        }
    }
}

/// Prepaid original stop and directory controls retained independently of
/// Context holdings. This slot is local to its trusted device worker.
pub struct RequesterSlot(RefCell<Option<Resident>>);

impl RequesterSlot {
    /// # Safety
    /// Own this complete physical isolation group. Exclude hotplug, reset,
    /// alternate routing, source spoofing, peer paths, ATS and passthrough.
    /// Settle all earlier requests, caches and fabric transactions. Preserve
    /// these guarantees until reclaim. Only an admitted, retained DMA worker may reopen the source.
    pub unsafe fn admit(
        tree: &DeviceTree<'_>,
        host: NodeId<'_>,
        requester: u16,
        mut control: RequesterControl,
    ) -> Result<Self, (RequesterControl, Error)> {
        let mut validate = || -> Result<u32, Error> {
            let input = control.singleton_input(tree, host, requester)?;
            if control.function.enabled().map_err(|_| Error::State)? {
                return Err(Error::Busy);
            }
            Ok(input)
        };
        match validate() {
            Ok(input) => Ok(Self(RefCell::new(Some(Resident {
                generation: None,
                reservation: None,
                qualified: true,
                guarded_nest: None,
                control,
                dma: None,
                peer: None,
                input,
                current: None,
            })))),
            Err(e) => Err((control, e)),
        }
    }

    pub fn id(&'static self) -> RequesterSlotId {
        RequesterSlotId(NonZeroUsize::new(ptr::from_ref(self).addr()).expect("resident source"))
    }

    /// Reserve one original future association without enabling a native source.
    pub fn reserve(&'static self, context: ContextId) -> Result<RequesterReservation, Error> {
        let mut inner = self.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let local = inner.as_mut().ok_or(Error::Gone)?;
        if !local.qualified {
            return Err(Error::Shut);
        }
        if local.current.is_some() || local.reservation.is_some() {
            return Err(Error::Busy);
        }
        let generation = Generation::next(local.generation).ok_or(Error::Exhausted)?;
        let id = RequesterReservation {
            context,
            source: self.id(),
            generation,
        };
        local.generation = Some(generation);
        local.reservation = Some(id);
        Ok(id)
    }

    pub(in crate::basis::nest) fn while_reserved<R>(
        &self,
        id: RequesterReservation,
        action: impl FnOnce() -> Result<R, Error>,
    ) -> Result<R, Error> {
        let inner = self.0.try_borrow().map_err(|_| Error::Busy)?;
        let original = inner.as_ref().ok_or(Error::Gone)?;
        if !original.qualified || original.reservation != Some(id) {
            return Err(Error::Gone);
        }
        action()
    }

    pub fn cancel_reservation(&self, id: RequesterReservation) -> Result<(), Error> {
        let mut inner = self.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let local = inner.as_mut().ok_or(Error::Gone)?;
        if local.reservation != Some(id) {
            return Err(Error::Gone);
        }
        local.reservation = None;
        Ok(())
    }

    /// Check a proposed firmware route against the original physical controls
    /// before permitting an owner to change the topology. A widening or
    /// mismatch closes new admission. The owner must keep the original routes
    /// in force until all commands have drained and the controls are reclaimed.
    pub fn recheck_topology(
        &self,
        tree: &DeviceTree<'_>,
        host: NodeId<'_>,
        requester: u16,
    ) -> Result<(), Error> {
        let mut inner = self.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let local = inner.as_mut().ok_or(Error::Gone)?;
        if !local.qualified {
            return Err(Error::Shut);
        }
        if local.peer.is_some() {
            local.withdraw_qualification();
            return Err(Error::Scope);
        }
        if local.control.singleton_input(tree, host, requester) == Ok(local.input) {
            return Ok(());
        }
        local.withdraw_qualification();
        Err(Error::Scope)
    }

    /// Close qualification before any topology change, keeping the original
    /// routes stopped and exclusively controlled until withdrawal and reclaim.
    pub fn withdraw_qualification(&self) -> Result<(), Error> {
        let mut inner = self.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let local = inner.as_mut().ok_or(Error::Gone)?;
        local.withdraw_qualification();
        Ok(())
    }

    pub fn association(&self) -> Result<Option<RequesterAssociation>, Error> {
        Ok(self
            .0
            .try_borrow()
            .map_err(|_| Error::Busy)?
            .as_ref()
            .ok_or(Error::Gone)?
            .current
            .map(|association| association.original))
    }

    /// Close the original source association. The device worker advances the
    /// original native command even if the initiating caller leaves.
    pub fn begin_unbind(&self, original: RequesterAssociation) -> Result<(), Error> {
        let mut local = self.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let association = local
            .as_mut()
            .and_then(|resident| resident.current.as_mut())
            .filter(|a| a.original == original)
            .ok_or(Error::Gone)?;
        association.withdrawing = true;
        Ok(())
    }

    /// Recover the original independent controls only after the last binding
    /// has returned its exact tree. Reclamation permanently closes this slot.
    pub fn reclaim(&self) -> Result<RequesterControl, Error> {
        let mut local = self.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let resident = local.as_ref().ok_or(Error::Gone)?;
        if resident.peer.is_some()
            || resident.guarded_nest.is_some()
            || resident.current.is_some()
            || resident.dma.is_some()
            || resident.reservation.is_some()
        {
            return Err(Error::Busy);
        }
        Ok(local.take().expect("checked controls").control)
    }
}

impl Nest {
    /// Bounded discovery even after the initiating Context holding is gone.
    pub fn context_requester(&self, context: ContextId) -> Result<Option<RequesterSlotId>, Error> {
        self.state.acquire(|state| {
            Ok(state
                .context_record(context)?
                .requester
                .map(|member| member.source))
        })?
    }
}

impl LocalNest<'_, '_> {
    /// The exclusive, previously qualified source and the complete target
    /// holding chain admit one original binding. The source stays stopped.
    pub fn bind_requester(
        &mut self,
        context: ContextId,
        permit: HoldingAccess<ContextPermit>,
        source: &'static RequesterSlot,
        pscid: u32,
        mode: TurnMode,
    ) -> Result<RequesterAssociation, Error> {
        self.bind_stopped(context, permit, source, pscid, false, None, None, mode)
    }

    /// Keep the original BindRequester grant registered through native
    /// withdrawal. Closing any ancestor also withdraws a late installation.
    pub fn bind_requester_continuous(
        &mut self,
        context: ContextId,
        permit: HoldingAccess<ContextPermit>,
        source: &'static RequesterSlot,
        pscid: u32,
        mode: TurnMode,
    ) -> Result<RequesterAssociation, Error> {
        self.bind_stopped(context, permit, source, pscid, true, None, None, mode)
    }

    /// Bind the exact projected view to its closed source. Physical and
    /// logical gates remain continuous through withdrawal.
    pub fn bind_projected_requester(
        &mut self,
        id: ProjectionId,
        permit: HoldingAccess<ContextPermit>,
        source: &'static RequesterSlot,
        pscid: u32,
        mode: TurnMode,
    ) -> Result<RequesterAssociation, Error> {
        self.bind_stopped(
            id.context(),
            permit,
            source,
            pscid,
            true,
            Some(id),
            None,
            mode,
        )
    }

    pub fn bind_reserved_requester(
        &mut self,
        projection: ProjectionId,
        permit: HoldingAccess<ContextPermit>,
        source: &'static RequesterSlot,
        reservation: RequesterReservation,
        pscid: u32,
        mode: TurnMode,
    ) -> Result<RequesterAssociation, Error> {
        if reservation.context != projection.context() || reservation.source != source.id() {
            return Err(Error::Scope);
        }
        self.bind_stopped(
            projection.context(),
            permit,
            source,
            pscid,
            true,
            Some(projection),
            Some(reservation),
            mode,
        )
    }

    fn bind_stopped(
        &mut self,
        context: ContextId,
        permit: HoldingAccess<ContextPermit>,
        source: &'static RequesterSlot,
        pscid: u32,
        continuous: bool,
        projection: Option<ProjectionId>,
        reservation: Option<RequesterReservation>,
        mode: TurnMode,
    ) -> Result<RequesterAssociation, Error> {
        if context.nest() != self.id() {
            return Err(Error::Scope);
        }
        let mut inner = source.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let local = inner.as_mut().ok_or(Error::Gone)?;
        if local.guarded_nest.is_some_and(|id| id != context.nest()) {
            return Err(Error::Busy);
        }
        if !local.qualified {
            return Err(Error::Shut);
        }
        if local.reservation != reservation {
            return Err(Error::Gone);
        }
        if local.current.is_some() {
            return Err(Error::Busy);
        }
        if local.control.function.enabled().map_err(|_| Error::State)? {
            return Err(Error::Busy);
        }
        if let Some(peer) = &mut local.peer
            && !peer.stopped()?
        {
            return Err(Error::Busy);
        }
        let nesting = self.binding;
        let admission = projection
            .map(|id| nesting.projection_admission(id))
            .transpose()?;
        let mut space = TurnWorkspace::<{ HOLDING_TURNS + 2 + 2 * pend::MAX_DEPTH }>::new();
        let mut plan = space.plan();
        plan.insert(nesting.state()).expect("original Nest");
        permit.plan(&mut plan).map_err(Error::Pend)?;
        if let Some(original) = &admission {
            original.plan(&mut plan)?;
        }
        plan.acquire(mode, |held| {
            let grant = permit.resolve(held).map_err(Error::Pend)?;
            if grant.id != context || !grant.rights.covers(ContextRights::BindRequester) {
                return Err(Error::Scope);
            }
            if let Some(original) = &admission && !original.device_active(nesting, held, source.id(), reservation)? { return Err(Error::Shut); }
            let state = held.access(nesting.state()).expect("original Nest");
            if state.record(context.nest())?.phase != Phase::Open {
                return Err(Error::Shut);
            }
            if local.guarded_nest.is_some()
                && !state.exclusions.iter().flatten().any(|duty| {
                    duty.source == source.id() && Some(duty.projection) == projection
                })
            {
                return Err(Error::Busy);
            }
            let record = state.context_record(context)?;
            if record.view.phase != Phase::Open {
                return Err(Error::Shut);
            }
            let key = context.directory_position().ok_or(Error::Scope)?;
            let edge = if continuous {
                let target = NestId::use_target::<RequesterAssociation>(Key::new(
                    context.nest(),
                    key.slot(),
                    key.generation(),
                ));
                Some(permit.prepare_use(held, target).map_err(Error::Pend)?)
            } else {
                None
            };
            let slot = &mut self.context_material.as_mut().expect("published Contexts")
                [key.slot().index()];
            if !matches!(slot, Some(Material::Device(_, work)) if work.as_ref().map(|w| w.id) == projection) {
                return Err(Error::State);
            }
            if let Some(peer) = &local.peer && let Some(Material::Device(tree, _)) = slot.as_ref() {
                local.control.controller.check_pair(local.input, peer.input, tree.physical(), pscid).map_err(Error::Iommu)?;
            }
            let Some(Material::Device(tree, work)) = slot.take() else {
                unreachable!()
            };
            // The exact idle tree and its paid data view remain retained. The native owner
            // reserves its exact command and directory position before writing.
            match unsafe { tree.begin_binding(&mut local.control.controller, local.input, pscid) } {
                Ok(usage) => {
                    let original = RequesterAssociation {
                        context,
                        binding: usage.binding(),
                    };
                    *slot = Some(Material::DeviceBound(usage, work));
                    let grant = edge.map(|prepared| prepared.publish(held));
                    let state = held.access(nesting.state()).expect("original Nest");
                    state
                        .context_record(context)
                        .expect("validated Context")
                        .requester = Some(Member {
                        source: source.id(),
                        grant,
                        revoking: false,
                    });
                    local.current = Some(Association {
                        reservation: local.reservation.take(),
                        original,
                        projection,
                        withdrawing: false,
                        dma_pending: false,
                    });
                    Ok(original)
                }
                Err((tree, e)) => {
                    *slot = Some(Material::Device(tree, work));
                    Err(Error::Iommu(e))
                }
            }
        })?
    }

    /// Observe one native command or start withdrawal. Closing either the
    /// Context or its parent forces withdrawal even if publication was late.
    pub fn advance_requester(
        &mut self,
        original: RequesterAssociation,
        source: &'static RequesterSlot,
        mode: TurnMode,
    ) -> Result<RequesterProgress, Error> {
        if original.context.nest() != self.id() {
            return Err(Error::Scope);
        }
        let mut inner = source.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let local = inner.as_mut().ok_or(Error::Gone)?;
        if local.current.map(|a| a.original) != Some(original) {
            return Err(Error::Gone);
        }
        let context = original.context;
        let nesting = self.binding;
        // An accepted aperture belongs to exactly one preclaimed device
        // request. Keep its driver, tree and data exposure until all effects
        // settle, including an uncertain enable or a partial submission.
        let primary = local.current.as_mut().expect("checked association");
        let primary_drained = if primary.dma_pending {
            if local
                .dma
                .as_mut()
                .expect("retained device worker")
                .drained()
            {
                local.control.function.stop().map_err(|_| Error::State)?;
                primary.dma_pending = false;
            }
            !primary.dma_pending
        } else {
            if local.control.function.enabled().map_err(|_| Error::State)? {
                return Err(Error::Busy);
            }
            true
        };
        let peer_drained = match &mut local.peer {
            Some(peer) => peer.drain()?,
            None => true,
        };
        if !primary_drained || !peer_drained {
            return Ok(RequesterProgress::Pending);
        }
        let grant = nesting.state().acquire(|state| {
            let member = state
                .context_record(context)?
                .requester
                .ok_or(Error::Gone)?;
            if member.source != source.id() {
                return Err(Error::Scope);
            }
            Ok(member.grant)
        })??;
        let projection = local.current.expect("checked association").projection;
        let admission = projection
            .map(|id| nesting.projection_admission(id))
            .transpose()?;
        let mut space = TurnWorkspace::<{ 2 + 3 * pend::MAX_DEPTH }>::new();
        let mut plan = space.plan();
        plan.insert(nesting.state()).expect("original Nest");
        if let Some(grant) = grant {
            grant.plan_admission(&mut plan).map_err(Error::Pend)?;
        }
        if let Some(original) = &admission {
            original.plan(&mut plan)?;
        }
        plan.acquire(mode, |held| {
            let projected = admission
                .as_ref()
                .map(|original| {
                    original.device_active(
                        nesting,
                        held,
                        source.id(),
                        local.current.expect("original association").reservation,
                    )
                })
                .transpose()?
                .unwrap_or(true);
            let open = match grant
                .map(|original| original.check_admission(held))
                .transpose()
            {
                Ok(_) => true,
                Err(pend::Error::Revoked) => false,
                Err(error) => return Err(Error::Pend(error)),
            };
            let state = held.access(nesting.state()).expect("original Nest");
            let parent = state.record(context.nest())?.phase;
            let record = state.context_record(context)?;
            let member = record.requester.ok_or(Error::Gone)?;
            if member.source != source.id() || member.grant != grant {
                return Err(Error::Scope);
            }
            let key = context.directory_position().ok_or(Error::Scope)?;
            let slot = &mut self.context_material.as_mut().expect("published Contexts")
                [key.slot().index()];
            let Some(Material::DeviceBound(usage, work)) = slot.as_mut() else {
                return Err(Error::State);
            };
            if work.as_ref().map(|w| w.id) != projection {
                return Err(Error::Scope);
            }
            assert_eq!(usage.binding(), original.binding);
            let association = local.current.as_mut().expect("checked source association");
            association.withdrawing |= !projected
                || !open
                || member.revoking
                || parent != Phase::Open
                || record.view.phase != Phase::Open;
            let controller = &mut local.control.controller;
            let phase = match usage.observe(controller) {
                Ok(phase) => phase,
                Err(iommu::Error::Busy) => return Ok(RequesterProgress::Pending),
                Err(error) => return Err(Error::Iommu(error)),
            };
            if phase == TreeUsePhase::Active
                && let Some(peer) = &mut local.peer
            {
                match peer.advance(controller, original.binding, association.withdrawing) {
                    Ok(true) => {}
                    Ok(false) | Err(iommu::Error::Busy) => return Ok(RequesterProgress::Pending),
                    Err(error) => {
                        association.withdrawing = true;
                        return Err(Error::Iommu(error));
                    }
                }
            }
            match phase {
                TreeUsePhase::Active if association.withdrawing => {
                    // The original source is stopped. Any accepted request
                    // has passed its independent retained drain above.
                    unsafe { usage.begin_withdrawal(controller) }.map_err(Error::Iommu)?;
                    Ok(RequesterProgress::Pending)
                }
                TreeUsePhase::Active => Ok(RequesterProgress::Installed),
                TreeUsePhase::Withdrawn => {
                    let Some(Material::DeviceBound(usage, work)) = slot.take() else {
                        unreachable!()
                    };
                    *slot = Some(Material::Device(
                        usage
                            .into_withdrawn_tree()
                            .ok()
                            .expect("confirmed withdrawal"),
                        work,
                    ));
                    record.requester = None;
                    if let Some(grant) = grant {
                        grant
                            .unregister(held)
                            .expect("original requester registration");
                    }
                    local.current = None;
                    Ok(RequesterProgress::Returned)
                }
                _ => Ok(RequesterProgress::Pending),
            }
        })?
    }
}

impl LocalNest<'_, '_> {
    /// Fund independent address exclusion before the selected device can
    /// issue a request. This profile conservatively reserves the address
    /// across the whole Nest. The native singleton owner retains both controls.
    pub fn prepay_requester_exclusion(
        &mut self,
        projection: ProjectionId,
        source: &'static RequesterSlot,
    ) -> Result<super::super::Exclusion, Error> {
        if projection.mapping().nest() != self.id() {
            return Err(Error::Scope);
        }
        let context = projection.context();
        let position = context
            .directory_position()
            .ok_or(Error::Scope)?
            .slot()
            .index();
        if !matches!(self.context_material.as_ref().and_then(|slots| slots.get(position)), Some(Some(Material::Device(_, Some(work)))) if work.id == projection)
        {
            return Err(Error::State);
        }
        let mut local = source.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let local = local.as_mut().ok_or(Error::Gone)?;
        if let Some(peer) = &mut local.peer
            && !peer.stopped()?
        {
            return Err(Error::Busy);
        }
        if local.current.is_some()
            || local.guarded_nest.is_some_and(|id| id != self.id())
            || !local.qualified
            || local.control.function.enabled().map_err(|_| Error::State)?
        {
            return Err(Error::Busy);
        }
        self.binding.state().acquire(|state| {
            if state.record(self.id())?.phase != Phase::Open
                || state.context_record(context)?.view.phase != Phase::Open
            {
                return Err(Error::Shut);
            }
            if state
                .exclusions
                .iter()
                .flatten()
                .any(|duty| duty.source == source.id() && duty.projection == projection)
            {
                return Err(Error::Busy);
            }
            let range = state.exclusion_range(projection, source.id(), local.reservation)?;
            let slot = state
                .exclusions
                .iter_mut()
                .find(|slot| slot.is_none())
                .ok_or(Error::Capacity)?;
            let duty = super::super::Exclusion {
                projection,
                range,
                source: source.id(),
            };
            *slot = Some(duty);
            local.guarded_nest = Some(self.id());
            Ok(duty)
        })?
    }
}

impl Nest {
    /// Recheck the exact stopped native source after original leaf removal.
    /// The Mapping, data or table tree may already have been returned.
    pub fn settle_requester_exclusion(
        &self,
        duty: super::super::Exclusion,
        source: &'static RequesterSlot,
    ) -> Result<(), Error> {
        if duty.source != source.id() {
            return Err(Error::Scope);
        }
        let mut local = source.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let local = local.as_mut().ok_or(Error::Gone)?;
        if local.guarded_nest != Some(duty.projection.mapping().nest()) {
            return Err(Error::Gone);
        }
        if let Some(peer) = &mut local.peer
            && !peer.stopped()?
        {
            return Err(Error::Busy);
        }
        if local.current.is_some() || local.control.function.enabled().map_err(|_| Error::State)? {
            return Err(Error::Busy);
        }
        self.state.acquire(|state| {
            state.record(duty.projection.mapping().nest())?;
            if state.projection_retained(duty.projection)? {
                return Err(Error::Busy);
            }
            let slot = state
                .exclusions
                .iter_mut()
                .find(|slot| **slot == Some(duty))
                .ok_or(Error::Gone)?;
            *slot = None;
            if !state
                .exclusions
                .iter()
                .flatten()
                .any(|record| record.source == source.id())
            {
                local.guarded_nest = None;
            }
            Ok(())
        })?
    }
}
