//! Exclusive admission, bounded DMA and original withdrawal of a PCI source.
mod dma;
mod group;

use super::super::{AssociationId, ProjectionId, Qualification};
use super::device::{Controller as NativeController, RequesterBinding, UsePhase};
use super::{
    ContextId, ContextOperation, ContextPermit, DeviceMaterial, Error, Nest, NestId, NestWorker,
    Phase, RequesterSlotId, TurnMode,
};
use crate::metal::identity::treaty::Generation;
use crate::metal::memory::access::treaty::command::CommandControl;
use crate::{
    basis::pend::{self, HOLDING_TURNS, HoldingAccess, Registration, UseTarget},
    metal::{identity::treaty::Key, sync::treaty::TurnWorkspace},
};
use core::{cell::RefCell, num::NonZeroUsize, ptr};
pub use dma::RequesterMembers;
pub use group::{RequesterPairObservation, RequesterPeer};

pub use crate::metal::memory::mmu::treaty::device::source::RequesterControl;
use crate::metal::memory::mmu::treaty::device::source::{Route, SourceProvider};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RequesterAssociation {
    id: AssociationId,
    pub binding: RequesterBinding,
}

impl RequesterAssociation {
    pub fn id(self) -> AssociationId {
        self.id
    }

    pub fn context(self) -> ContextId {
        self.id.context()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RequesterProgress {
    Pending,
    Installed,
    Returned,
}

#[derive(Clone, Copy)]
struct Association {
    original: RequesterAssociation,
    projection: Option<ProjectionId>,
    withdrawing: bool,
    dma_pending: bool,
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
        let context = ContextId::at(key.scope(), Key::new((), key.slot(), key.generation()));
        let slot = self
            .context_associations(context)?
            .find_map(|(slot, member)| (member.grant == Some(grant)).then_some(slot))
            .ok_or(Error::Scope)?;
        self.close_association(slot);
        Ok(true)
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum SourcePhase {
    Open,
    Closing,
}

enum Position {
    Vacant,
    Reserved(AssociationId),
    Occupied(Association),
}

impl Position {
    fn reservation(&self) -> Option<AssociationId> {
        match self {
            Self::Reserved(id) => Some(*id),
            _ => None,
        }
    }
    fn association(&self) -> Option<Association> {
        match self {
            Self::Occupied(original) => Some(*original),
            _ => None,
        }
    }
    fn association_mut(&mut self) -> Option<&mut Association> {
        match self {
            Self::Occupied(original) => Some(original),
            _ => None,
        }
    }
}

struct Resident {
    generation: Option<Generation>,
    phase: SourcePhase,
    guarded_nest: Option<NestId>,
    control: RequesterControl<NativeController>,
    dma: Option<&'static mut dyn CommandControl>,
    peer: Option<crate::metal::memory::mmu::treaty::device::peer::Peer>,
    input: u32,
    position: Position,
}

impl Resident {
    fn close(&mut self) {
        self.phase = SourcePhase::Closing;
        if matches!(self.position, Position::Reserved(_)) {
            self.position = Position::Vacant;
        }
        if let Some(active) = self.position.association_mut() {
            active.withdrawing = true;
        }
    }
}

/// Prepaid original stop and directory controls retained independently of
/// Context holdings. This slot is local to its trusted device worker.
pub struct RequesterSlot(RefCell<Option<Resident>>, &'static Qualification);

impl RequesterSlot {
    /// # Safety
    /// Own this complete physical isolation group. Exclude hotplug, reset,
    /// alternate routing, source spoofing, peer paths, ATS and passthrough.
    /// Settle all earlier requests, caches and fabric transactions. Preserve
    /// these guarantees until reclaim. Only an admitted, retained DMA worker may reopen the source.
    /// The original platform issuer certifies this entire group for the
    /// explicitly supplied qualification scope.
    pub unsafe fn admit<C: SourceProvider>(
        qualification: &'static Qualification,
        route: Route<'_, '_>,
        control: RequesterControl<C>,
    ) -> Result<Self, (RequesterControl<C>, Error)> {
        let mut control = RequesterControl {
            controller: control.controller.retain(),
            function: control.function,
        };
        let result = control.input(route).map_err(Error::from).and_then(|input| {
            match control.function.enabled() {
                Ok(false) => Ok(input),
                Ok(true) => Err(Error::Busy),
                Err(_) => Err(Error::State),
            }
        });
        let input = match result.and_then(|input| qualification.while_open(|| Ok(input))) {
            Ok(input) => input,
            Err(error) => {
                return Err((
                    RequesterControl {
                        controller: C::recover(control.controller)
                            .ok()
                            .expect("original supplied controller"),
                        function: control.function,
                    },
                    error,
                ));
            }
        };
        Ok(Self(
            RefCell::new(Some(Resident {
                generation: None,
                phase: SourcePhase::Open,
                guarded_nest: None,
                control,
                dma: None,
                peer: None,
                input,
                position: Position::Vacant,
            })),
            qualification,
        ))
    }

    pub fn id(&'static self) -> RequesterSlotId {
        RequesterSlotId {
            qualification: self.qualification().id(),
            slot: NonZeroUsize::new(ptr::from_ref(self).addr()).expect("resident source"),
        }
    }

    pub fn qualification(&self) -> &'static Qualification {
        self.1
    }

    /// Reserve one original future association without enabling a native source.
    pub fn reserve(&'static self, context: ContextId) -> Result<AssociationId, Error> {
        let mut inner = self.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let local = inner.as_mut().ok_or(Error::Gone)?;
        if local.phase == SourcePhase::Closing {
            return Err(Error::Shut);
        }
        self.qualification().while_open(|| {
            if !matches!(local.position, Position::Vacant) {
                return Err(Error::Busy);
            }
            let generation = Generation::next(local.generation).ok_or(Error::Exhausted)?;
            let id = AssociationId {
                context,
                source: self.id(),
                generation,
            };
            local.generation = Some(generation);
            local.position = Position::Reserved(id);
            Ok(id)
        })
    }

    pub(crate) fn while_admitting<R>(
        &self,
        action: impl FnOnce() -> Result<R, Error>,
    ) -> Result<R, Error> {
        let resident = self.0.try_borrow().map_err(|_| Error::Busy)?;
        let original = resident.as_ref().ok_or(Error::Gone)?;
        if original.phase != SourcePhase::Open {
            return Err(Error::Shut);
        }
        action()
    }

    pub(crate) fn while_reserved<R>(
        &self,
        id: AssociationId,
        action: impl FnOnce() -> Result<R, Error>,
    ) -> Result<R, Error> {
        let inner = self.0.try_borrow().map_err(|_| Error::Busy)?;
        let original = inner.as_ref().ok_or(Error::Gone)?;
        if original.position.reservation() != Some(id) {
            return Err(Error::Gone);
        }
        action()
    }

    pub fn cancel_reservation(&self, id: AssociationId) -> Result<(), Error> {
        let mut inner = self.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let local = inner.as_mut().ok_or(Error::Gone)?;
        if local.position.reservation() != Some(id) {
            return Err(Error::Gone);
        }
        local.position = Position::Vacant;
        Ok(())
    }

    /// Check a proposed firmware route against the original physical controls
    /// before permitting an owner to change the topology. A widening or
    /// mismatch closes new admission. The owner must keep the original routes
    /// in force until all commands have drained and the controls are reclaimed.
    pub fn recheck_topology(&self, route: Route<'_, '_>) -> Result<(), Error> {
        let mut inner = self.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let local = inner.as_mut().ok_or(Error::Gone)?;
        if local.phase == SourcePhase::Closing {
            return Err(Error::Shut);
        }
        if local.peer.is_some() {
            local.close();
            return Err(Error::Scope);
        }
        if local.control.input(route) == Ok(local.input) {
            return Ok(());
        }
        local.close();
        Err(Error::Scope)
    }

    /// Close this original source before a topology change. Keep the original
    /// routes stopped and exclusively controlled until withdrawal and reclaim.
    pub fn withdraw_qualification(&self) -> Result<(), Error> {
        let mut inner = self.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let local = inner.as_mut().ok_or(Error::Gone)?;
        local.close();
        Ok(())
    }

    pub fn association(&self) -> Result<Option<RequesterAssociation>, Error> {
        Ok(self
            .0
            .try_borrow()
            .map_err(|_| Error::Busy)?
            .as_ref()
            .ok_or(Error::Gone)?
            .position
            .association()
            .map(|association| association.original))
    }

    /// Close the original source association. The device worker advances the
    /// original native command even if the initiating caller leaves.
    pub fn begin_unbind(&self, original: RequesterAssociation) -> Result<(), Error> {
        let mut local = self.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let association = local
            .as_mut()
            .and_then(|resident| resident.position.association_mut())
            .filter(|a| a.original == original)
            .ok_or(Error::Gone)?;
        association.withdrawing = true;
        Ok(())
    }

    /// Recover the original independent controls only after the last binding
    /// has returned its exact tree. Reclamation permanently closes this slot.
    pub fn reclaim<C: SourceProvider>(&self) -> Result<RequesterControl<C>, Error> {
        let mut local = self.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let resident = local.as_ref().ok_or(Error::Gone)?;
        if resident.peer.is_some()
            || resident.guarded_nest.is_some()
            || resident.position.association().is_some()
            || resident.dma.is_some()
            || resident.position.reservation().is_some()
        {
            return Err(Error::Busy);
        }
        if !C::matches(&resident.control.controller) {
            return Err(Error::Scope);
        }
        let control = local.take().expect("checked controls").control;
        Ok(RequesterControl {
            controller: C::recover(control.controller)
                .ok()
                .expect("checked original controller"),
            function: control.function,
        })
    }
}

impl Nest {
    /// Bounded discovery even after the initiating Context holding is gone.
    pub fn context_requester(&self, context: ContextId) -> Result<Option<RequesterSlotId>, Error> {
        self.state.acquire(|state| {
            Ok(state
                .context_associations(context)?
                .next()
                .map(|(_, member)| member.id.source()))
        })?
    }
}

impl<W> NestWorker<'_, '_, W> {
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
        reservation: AssociationId,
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
        reservation: Option<AssociationId>,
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
        if local.phase == SourcePhase::Closing {
            return Err(Error::Shut);
        }
        if local.position.reservation() != reservation {
            return Err(Error::Gone);
        }
        if local.position.association().is_some() {
            return Err(Error::Busy);
        }
        let association = match reservation {
            Some(original) => original,
            None => AssociationId {
                context,
                source: source.id(),
                generation: Generation::next(local.generation).ok_or(Error::Exhausted)?,
            },
        };
        if local.control.function.enabled().map_err(|_| Error::State)? {
            return Err(Error::Busy);
        }
        if let Some(peer) = &mut local.peer
            && !peer.stopped()?
        {
            return Err(Error::Busy);
        }
        let nesting = self.locator;
        let admission = projection
            .map(|id| nesting.projection_admission(id))
            .transpose()?;
        let position = nesting.material_position(context)?;
        let custody = &self
            .context_material
            .as_ref()
            .and_then(|materials| materials.device(context, position))
            .ok_or(Error::State)?
            .native;
        if !custody.is_idle() {
            return Err(Error::State);
        }
        // The exclusive worker retains this original frozen root while the
        // Nest and the qualification admit its native binding.
        let address = custody.binding_address(mode).map_err(Error::Table)?;
        let mut space = TurnWorkspace::<{ HOLDING_TURNS + 3 + 2 * pend::MAX_DEPTH }>::new();
        let mut plan = space.plan();
        plan.insert(nesting.state()).expect("original Nest");
        source.qualification().plan(&mut plan)?;
        permit.plan(&mut plan).map_err(Error::Pend)?;
        if let Some(original) = &admission {
            original.plan(&mut plan)?;
        }
        plan.acquire(mode, |held| {
            source.qualification().check_open(held)?;
            let grant = permit.resolve(held).map_err(Error::Pend)?;
            if grant.id != context || !grant.rights.contains(ContextOperation::Associate) {
                return Err(Error::Scope);
            }
            if let Some(original) = &admission
                && !original.device_active(
                    nesting,
                    held,
                    source.qualification(),
                    source.id(),
                    Some(association),
                )?
            {
                return Err(Error::Shut);
            }
            let state = held.access(nesting.state()).expect("original Nest");
            if state.record(context.nest())?.phase != Phase::Open {
                return Err(Error::Shut);
            }
            if local.guarded_nest.is_some()
                && !state
                    .exclusions
                    .iter()
                    .flatten()
                    .any(|duty| duty.source == source.id() && Some(duty.projection) == projection)
            {
                return Err(Error::Busy);
            }
            state.reap_primary_peers(context.nest())?;
            let record = state.context_record(context)?;
            if record.view.phase != Phase::Open {
                return Err(Error::Shut);
            }
            if record.material().map(|slot| slot.index()) != Some(position) {
                return Err(Error::Scope);
            }
            let relation_slot = state.prepare_association()?;
            let edge = if continuous {
                let target = NestId::use_target::<RequesterAssociation>(Key::new(
                    context.nest(),
                    context.directory_position().slot(),
                    context.directory_position().generation(),
                ));
                Some(permit.prepare_use(held, target).map_err(Error::Pend)?)
            } else {
                None
            };
            let DeviceMaterial {
                native: custody,
                effects: work,
            } = self
                .context_material
                .as_mut()
                .and_then(|materials| materials.device_mut(context, position))
                .ok_or(Error::State)?;
            if work.only().original() != projection {
                return Err(Error::State);
            }
            if let Some(peer) = &local.peer {
                peer.check(
                    &local.control.controller,
                    local.input,
                    custody.idle().ok_or(Error::State)?,
                    &address,
                    pscid,
                )?;
            }
            let binding = unsafe {
                custody.bind(&mut local.control.controller, &address, local.input, pscid)
            }?;
            let original = RequesterAssociation {
                id: association,
                binding,
            };
            let grant = edge.map(|prepared| prepared.publish(held));
            let state = held.access(nesting.state()).expect("original Nest");
            state.attach_association(relation_slot, association, grant);
            local.generation = Some(association.generation);
            local.position = Position::Occupied(Association {
                original,
                projection,
                withdrawing: false,
                dma_pending: false,
            });
            Ok(original)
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
        if original.context().nest() != self.id() {
            return Err(Error::Scope);
        }
        let mut inner = source.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let local = inner.as_mut().ok_or(Error::Gone)?;
        if local.position.association().map(|a| a.original) != Some(original) {
            return Err(Error::Gone);
        }
        let context = original.context();
        let nesting = self.locator;
        // An accepted aperture belongs to exactly one preclaimed device
        // request. Keep its driver, tree and data exposure until all effects
        // settle, including an uncertain enable or a partial submission.
        let primary = local
            .position
            .association_mut()
            .expect("checked association");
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
        let grant = nesting
            .state()
            .acquire(|state| state.association(original.id()).map(|member| member.grant))??;
        let projection = local
            .position
            .association()
            .expect("checked association")
            .projection;
        let admission = projection
            .map(|id| nesting.projection_admission(id))
            .transpose()?;
        let mut space = TurnWorkspace::<{ 3 + 3 * pend::MAX_DEPTH }>::new();
        let mut plan = space.plan();
        plan.insert(nesting.state()).expect("original Nest");
        source.qualification().plan(&mut plan)?;
        if let Some(grant) = grant {
            grant.plan_admission(&mut plan).map_err(Error::Pend)?;
        }
        if let Some(original) = &admission {
            original.plan(&mut plan)?;
        }
        plan.acquire(mode, |held| {
            let scope_open = source.qualification().is_open(held);
            let projected = admission
                .as_ref()
                .map(|admission| {
                    admission.device_active(
                        nesting,
                        held,
                        source.qualification(),
                        source.id(),
                        Some(original.id()),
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
            let member = state.association(original.id())?;
            if member.grant != grant {
                return Err(Error::Scope);
            }
            let relation_slot = state.association_position(original.id())?;
            let record = state.context_record(context)?;
            let position = record.material().ok_or(Error::Scope)?.index();
            let context_open = record.view.phase == Phase::Open;
            let DeviceMaterial {
                native: custody,
                effects: work,
            } = self
                .context_material
                .as_mut()
                .and_then(|materials| materials.device_mut(context, position))
                .ok_or(Error::State)?;
            if work.only().original() != projection {
                return Err(Error::Scope);
            }
            let usage = custody.bound_mut().ok_or(Error::State)?;
            assert_eq!(usage.binding(), original.binding);
            let association = local
                .position
                .association_mut()
                .expect("checked source association");
            association.withdrawing |= !scope_open
                || !projected
                || !open
                || member.stage == super::association::Stage::Closing
                || parent != Phase::Open
                || !context_open;
            if association.withdrawing {
                state.close_association(relation_slot);
            }
            let controller = &mut local.control.controller;
            let phase = usage.observe(controller)?;
            if phase == UsePhase::Active
                && let Some(peer) = &mut local.peer
            {
                match peer.advance_bound(controller, usage, association.withdrawing) {
                    Ok(true) => {}
                    Ok(false) => {
                        return Ok(RequesterProgress::Pending);
                    }
                    Err(error) => {
                        association.withdrawing = true;
                        state.close_association(relation_slot);
                        return Err(error.into());
                    }
                }
            }
            match phase {
                UsePhase::Active if association.withdrawing => {
                    // The original source is stopped. Any accepted request
                    // has passed its independent retained drain above.
                    unsafe { usage.begin_withdrawal(controller) }?;
                    Ok(RequesterProgress::Pending)
                }
                UsePhase::Active => Ok(RequesterProgress::Installed),
                UsePhase::Withdrawn => {
                    custody.finish_withdrawal()?;
                    state.detach_association(relation_slot, original.id());
                    if let Some(grant) = grant {
                        grant
                            .unregister(held)
                            .expect("original requester registration");
                    }
                    local.position = Position::Vacant;
                    Ok(RequesterProgress::Returned)
                }
                _ => Ok(RequesterProgress::Pending),
            }
        })?
    }
}

impl<W> NestWorker<'_, '_, W> {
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
        let position = self.locator.material_position(context)?;
        let material = self
            .context_material
            .as_ref()
            .and_then(|materials| materials.device(context, position))
            .ok_or(Error::State)?;
        if !material.native.is_idle() || material.effects.only().retained(projection).is_err() {
            return Err(Error::State);
        }
        let mut local = source.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let local = local.as_mut().ok_or(Error::Gone)?;
        if let Some(peer) = &mut local.peer
            && !peer.stopped()?
        {
            return Err(Error::Busy);
        }
        if local.position.association().is_some()
            || local.guarded_nest.is_some_and(|id| id != self.id())
            || local.phase == SourcePhase::Closing
            || local.control.function.enabled().map_err(|_| Error::State)?
        {
            return Err(Error::Busy);
        }
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(self.locator.state()).expect("original Nest");
        source.qualification().plan(&mut plan)?;
        plan.acquire(TurnMode::Fast, |held| {
            source.qualification().check_open(held)?;
            let state = held.access(self.locator.state()).expect("original Nest");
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
            let range =
                state.exclusion_range(projection, source.id(), local.position.reservation())?;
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
        if local.position.association().is_some()
            || local.control.function.enabled().map_err(|_| Error::State)?
        {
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
