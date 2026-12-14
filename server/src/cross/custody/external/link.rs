//! Exact admission, source control, binding and original withdrawal.
use super::{Custody, Material};

use crate::basis::nest::{DeckId, DeckOperation, DeckPermit, Error, Nest, NestId, Phase, PierId};
use crate::basis::nest::{DeckLocator, Exclusion, LinkId, Qualification, ViewId};
use crate::utils::identity::treaty::Generation;
use crate::utils::sync::treaty::TurnMode;
use crate::{
    basis::pend::{self, HOLDING_TURNS, HoldingAccess},
    utils::{identity::treaty::Key, sync::treaty::TurnWorkspace},
};
use core::{cell::RefCell, num::NonZeroUsize, ptr};
use metal::memory::access::treaty::command::CommandControl;
use metal::memory::mmu::treaty::external::{
    Controller as NativeController, RequesterBinding, UsePhase,
};

pub use metal::memory::mmu::treaty::external::source::RequesterControl;
use metal::memory::mmu::treaty::external::source::{Route, SourceProvider};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RequesterAssociation {
    pub(super) id: LinkId,
    pub binding: RequesterBinding,
}

impl RequesterAssociation {
    pub fn id(self) -> LinkId {
        self.id
    }

    pub fn context(self) -> DeckId {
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
pub(super) struct Association {
    pub(super) original: RequesterAssociation,
    pub(super) projection: Option<ViewId>,
    pub(super) activity: Activity,
}

/// A primary command always closes admission. The peer retains its own
/// independent drain claim, including for a peer-only submission.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Activity {
    Open,
    DrainingPrimary,
    Closing,
}

impl Association {
    fn close(&mut self) {
        if self.activity == Activity::Open {
            self.activity = Activity::Closing;
        }
    }

    pub(super) fn primary_pending(&self) -> bool {
        self.activity == Activity::DrainingPrimary
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum SourcePhase {
    Open,
    Closing,
}

pub(super) enum Position {
    Vacant,
    Reserved(LinkId),
    Occupied(Association),
}

impl Position {
    pub(super) fn reservation(&self) -> Option<LinkId> {
        match self {
            Self::Reserved(id) => Some(*id),
            _ => None,
        }
    }
    pub(super) fn association(&self) -> Option<Association> {
        match self {
            Self::Occupied(original) => Some(*original),
            _ => None,
        }
    }
    pub(super) fn association_mut(&mut self) -> Option<&mut Association> {
        match self {
            Self::Occupied(original) => Some(original),
            _ => None,
        }
    }
}

pub(super) struct Resident {
    pub(super) generation: Option<Generation>,
    pub(super) phase: SourcePhase,
    pub(super) guarded_nest: Option<NestId>,
    pub(super) control: RequesterControl<NativeController>,
    pub(super) command: Option<&'static mut dyn CommandControl>,
    pub(super) peer: Option<metal::memory::mmu::treaty::external::peer::Peer>,
    pub(super) input: u32,
    pub(super) position: Position,
}

impl Resident {
    pub(super) fn close(&mut self) {
        self.phase = SourcePhase::Closing;
        if matches!(self.position, Position::Reserved(_)) {
            self.position = Position::Vacant;
        }
        if let Some(active) = self.position.association_mut() {
            active.close();
        }
    }
}

/// Prepaid original stop and directory controls retained independently of
/// Context holdings. This slot is local to its trusted device worker.
pub struct RequesterSlot(
    pub(super) RefCell<Option<Resident>>,
    pub(super) &'static Qualification,
);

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
                command: None,
                peer: None,
                input,
                position: Position::Vacant,
            })),
            qualification,
        ))
    }

    pub fn id(&'static self) -> PierId {
        PierId {
            qualification: self.qualification().id(),
            slot: NonZeroUsize::new(ptr::from_ref(self).addr()).expect("resident source"),
        }
    }

    pub fn qualification(&self) -> &'static Qualification {
        self.1
    }

    /// Reserve one original future association without enabling a native source.
    pub fn reserve(&'static self, context: DeckId) -> Result<LinkId, Error> {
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
            let id = LinkId {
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
        id: LinkId,
        action: impl FnOnce() -> Result<R, Error>,
    ) -> Result<R, Error> {
        let inner = self.0.try_borrow().map_err(|_| Error::Busy)?;
        let original = inner.as_ref().ok_or(Error::Gone)?;
        if original.position.reservation() != Some(id) {
            return Err(Error::Gone);
        }
        action()
    }

    pub fn cancel_reservation(&self, id: LinkId) -> Result<(), Error> {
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
        association.close();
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
            || resident.command.is_some()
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

impl Custody {
    /// The exclusive, previously qualified source and the complete target
    /// holding chain admit one original binding. The source stays stopped.
    pub fn bind_requester(
        &mut self,
        context: DeckId,
        permit: HoldingAccess<DeckPermit>,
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
        context: DeckId,
        permit: HoldingAccess<DeckPermit>,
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
        id: ViewId,
        permit: HoldingAccess<DeckPermit>,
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
        projection: ViewId,
        permit: HoldingAccess<DeckPermit>,
        source: &'static RequesterSlot,
        reservation: LinkId,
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
        context: DeckId,
        permit: HoldingAccess<DeckPermit>,
        source: &'static RequesterSlot,
        pscid: u32,
        continuous: bool,
        projection: Option<ViewId>,
        reservation: Option<LinkId>,
        mode: TurnMode,
    ) -> Result<RequesterAssociation, Error> {
        if context != self.context() {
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
            None => LinkId {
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
        let nesting = self.locator();
        let logical = DeckLocator::candidate(nesting.slot, context);
        let views = logical.deck_views::<1>(source.qualification())?;
        if context != self.context() {
            return Err(Error::Scope);
        }
        let custody = &self.payload.native;
        if !custody.is_idle() {
            return Err(Error::State);
        }
        // The exclusive worker retains this original frozen root while the
        // Nest and the qualification admit its native binding.
        let address = custody.binding_address(mode).map_err(Error::Table)?;
        let mut space = TurnWorkspace::<{ HOLDING_TURNS + 6 + 3 * pend::CHAIN_TURNS }>::new();
        let mut pins = [const { None }; 4 * pend::CHAIN_TURNS];
        let mut plan = space.plan_with_pins(&mut pins);
        plan.insert(nesting.state()).expect("original Nest");
        views.plan(&mut plan)?;
        permit.plan(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            source.qualification().check_open(held)?;
            let grant = permit.resolve(held).map_err(Error::Pend)?;
            if grant.id != context || !grant.rights.contains(DeckOperation::Associate) {
                return Err(Error::Scope);
            }
            views.refresh_for_single_source(logical, held, projection, association)?;
            let state = held.access(nesting.state()).expect("original Nest");
            if state.deck_links(context)?.next().is_some() {
                return Err(Error::Busy);
            }
            if state.record(context.nest())?.phase != Phase::Living {
                return Err(Error::Shut);
            }
            if local.guarded_nest.is_some()
                && !projection.is_some_and(|id| state.has_view_exclusion(source.id(), id))
            {
                return Err(Error::Busy);
            }
            if state.deck_phase(context)? != Phase::Living {
                return Err(Error::Shut);
            }
            self.check(state)?;
            let relation_slot = state.prepare_link()?;
            let edge = if continuous {
                let target = NestId::use_target::<LinkId>(Key::new(
                    context.nest(),
                    context.directory_position().slot(),
                    context.directory_position().generation(),
                ));
                Some(permit.prepare_use(held, target).map_err(Error::Pend)?)
            } else {
                None
            };
            let Material {
                native: custody,
                effects: work,
                ..
            } = &mut self.payload;
            if work.only().original() != projection {
                return Err(Error::State);
            }
            if let Some(peer) = &local.peer {
                custody.check_peer(
                    peer,
                    &local.control.controller,
                    local.input,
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
            state.attach_link(relation_slot, association, grant);
            local.generation = Some(association.generation);
            local.position = Position::Occupied(Association {
                original,
                projection,
                activity: Activity::Open,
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
        if original.context() != self.context() {
            return Err(Error::Scope);
        }
        let mut inner = source.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let local = inner.as_mut().ok_or(Error::Gone)?;
        if local.position.association().map(|a| a.original) != Some(original) {
            return Err(Error::Gone);
        }
        let context = original.context();
        let nesting = self.locator();
        // An accepted aperture belongs to exactly one preclaimed device
        // request. Keep its driver, tree and data exposure until all effects
        // settle, including an uncertain enable or a partial submission.
        let primary = local
            .position
            .association_mut()
            .expect("checked association");
        let primary_drained = if primary.primary_pending() {
            if local
                .command
                .as_mut()
                .expect("retained device worker")
                .drained()
            {
                local.control.function.stop().map_err(|_| Error::State)?;
                primary.activity = Activity::Closing;
            }
            !primary.primary_pending()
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
            .map(|id| nesting.view_admission(id))
            .transpose()?;
        let mut space = TurnWorkspace::<{ 3 + 4 * pend::CHAIN_TURNS }>::new();
        let mut pins = [const { None }; 4 * pend::CHAIN_TURNS];
        let mut plan = space.plan_with_pins(&mut pins);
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
                    admission.refresh_for_source(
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
            let relation_slot = state.link_position(original.id())?;
            let context_open = state.deck_phase(context)? == Phase::Living;
            self.check(state)?;
            let Material {
                native: custody,
                effects: work,
                ..
            } = &mut self.payload;
            if work.only().original() != projection {
                return Err(Error::Scope);
            }
            let binding = custody.binding().ok_or(Error::State)?;
            assert_eq!(binding, original.binding);
            let association = local
                .position
                .association_mut()
                .expect("checked source association");
            if !scope_open
                || !projected
                || !open
                || member.stage == crate::basis::nest::deck::link::Stage::Closing
                || parent != Phase::Living
                || !context_open
            {
                association.close();
            }
            let closing = association.activity != Activity::Open;
            if closing {
                state.close_link(relation_slot, original.id())?;
            }
            let controller = &mut local.control.controller;
            let phase = custody.observe_binding(controller)?;
            if phase == UsePhase::Active
                && let Some(peer) = &mut local.peer
            {
                match custody.advance_peer(peer, controller, closing) {
                    Ok(true) => {}
                    Ok(false) => {
                        return Ok(RequesterProgress::Pending);
                    }
                    Err(error) => {
                        association.close();
                        state.close_link(relation_slot, original.id())?;
                        return Err(error.into());
                    }
                }
            }
            match phase {
                UsePhase::Active if closing => {
                    // The original source is stopped. Any accepted request
                    // has passed its independent retained drain above.
                    unsafe { custody.begin_withdrawal(controller) }?;
                    Ok(RequesterProgress::Pending)
                }
                UsePhase::Active => Ok(RequesterProgress::Installed),
                UsePhase::Withdrawn => {
                    custody.finish_withdrawal()?;
                    if let Some(grant) = grant {
                        grant
                            .unregister(held)
                            .expect("original requester registration");
                    }
                    held.access(nesting.state())
                        .expect("original Nest")
                        .detach_link(relation_slot, original.id());
                    local.position = Position::Vacant;
                    Ok(RequesterProgress::Returned)
                }
                _ => Ok(RequesterProgress::Pending),
            }
        })?
    }
}

impl Custody {
    /// Fund independent address exclusion before the selected device can
    /// issue a request. This profile conservatively reserves the address
    /// across the whole Nest. The native singleton owner retains both controls.
    pub fn prepay_requester_exclusion(
        &mut self,
        projection: ViewId,
        source: &'static RequesterSlot,
    ) -> Result<Exclusion, Error> {
        if projection.mapping().nest() != self.id() {
            return Err(Error::Scope);
        }
        let context = projection.context();
        if context != self.context() {
            return Err(Error::Scope);
        }
        let material = &self.payload;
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
        plan.insert(self.locator().state()).expect("original Nest");
        source.qualification().plan(&mut plan)?;
        plan.acquire(TurnMode::Fast, |held| {
            source.qualification().check_open(held)?;
            let state = held.access(self.locator().state()).expect("original Nest");
            self.check(state)?;
            if state.record(self.id())?.phase != Phase::Living
                || state.deck_phase(context)? != Phase::Living
            {
                return Err(Error::Shut);
            }
            if state.has_view_exclusion(source.id(), projection) {
                return Err(Error::Busy);
            }
            let range =
                state.exclusion_range(projection, source.id(), local.position.reservation())?;
            let position = state.vacant_exclusion()?;
            let duty = Exclusion {
                projection,
                range,
                source: source.id(),
            };
            state.publish_exclusion(position, duty);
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
        duty: Exclusion,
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
            state.settle_exclusion(duty)?;
            if !state.has_source_exclusions(source.id()) {
                local.guarded_nest = None;
            }
            Ok(())
        })?
    }
}
