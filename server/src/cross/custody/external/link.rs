//! Exact admission, source control, binding and original withdrawal.
use super::{Custody, Material};

use crate::basis::nest::view::ViewPositions;
use crate::basis::nest::{
    DeckId, DeckOperation, DeckPermit, Error, NestId, NestStorage, Phase, PierId,
};
use crate::basis::nest::{DeckLocator, Exclusion, LinkId, Qualification, ViewId};
use crate::utils::identity::treaty::{LocalPosition, Outcome};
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

    pub fn deck(self) -> DeckId {
        self.id.deck()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RequesterProgress {
    Pending,
    Installed,
    Returned,
}

pub(super) struct Association {
    deck: DeckId,
    binding: RequesterBinding,
    projection: Option<ViewPositions>,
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
    pub(super) fn view(&self) -> Option<ViewId> {
        self.projection
            .map(|positions| ViewId::at(self.deck, positions))
    }

    fn close(&mut self) {
        if self.activity == Activity::Open {
            self.activity = Activity::Closing;
        }
    }

    pub(super) fn primary_pending(&self) -> bool {
        self.activity == Activity::DrainingPrimary
    }
}

// The original slot issues one generation on reservation or direct
// binding. Binding a reservation completes that same issuance.
type Position = LocalPosition<Outcome<DeckId, Association>>;

pub(super) struct Resident {
    pub(super) closing: bool,
    pub(super) guarded_nest: Option<NestId>,
    pub(super) control: RequesterControl<NativeController>,
    pub(super) command: Option<&'static mut dyn CommandControl>,
    pub(super) peer: Option<metal::memory::mmu::treaty::external::peer::Peer>,
    pub(super) input: u32,
    pub(super) position: Position,
}

impl Resident {
    pub(super) fn close(&mut self) {
        self.closing = true;
        if self.position.state.pending().is_some() {
            self.position.state = Outcome::Vacant;
        }
        if let Some(active) = self.position.state.ready_mut() {
            active.close();
        }
    }
}

/// Prepaid original stop and directory controls retained independently of
/// Deck holdings. This slot is local to its trusted device worker.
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
                closing: false,
                guarded_nest: None,
                control,
                command: None,
                peer: None,
                input,
                position: LocalPosition {
                    generation: None,
                    audience: (),
                    state: Outcome::Vacant,
                },
            })),
            qualification,
        ))
    }

    pub fn id(&'static self) -> PierId {
        self.pier()
    }

    // Only permanent slots can reserve or bind. An ordinary observation
    // recovers that exact address while the original position is occupied.
    fn pier(&self) -> PierId {
        PierId {
            qualification: self.qualification().id(),
            slot: NonZeroUsize::new(ptr::from_ref(self).addr()).expect("resident source"),
        }
    }

    pub fn qualification(&self) -> &'static Qualification {
        self.1
    }

    fn issued(&self, position: &Position, deck: DeckId) -> LinkId {
        LinkId {
            deck,
            source: self.pier(),
            generation: position.generation.expect("issued position"),
        }
    }

    fn reservation(&self, position: &Position) -> Option<LinkId> {
        position
            .state
            .pending()
            .map(|&deck| self.issued(position, deck))
    }

    pub(super) fn current(&self, position: &Position) -> Option<RequesterAssociation> {
        let association = position.state.ready()?;
        Some(RequesterAssociation {
            id: self.issued(position, association.deck),
            binding: association.binding,
        })
    }

    pub(super) fn retained<'a>(
        &self,
        position: &'a mut Position,
        original: RequesterAssociation,
    ) -> Result<&'a mut Association, Error> {
        if self.current(position) != Some(original) {
            return Err(Error::Gone);
        }
        Ok(position.state.ready_mut().expect("checked association"))
    }

    /// Reserve one original future association without enabling a native source.
    pub fn reserve(&'static self, deck: DeckId) -> Result<LinkId, Error> {
        let mut inner = self.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let local = inner.as_mut().ok_or(Error::Gone)?;
        if local.closing {
            return Err(Error::Shut);
        }
        self.qualification().while_open(|| {
            if !matches!(local.position.state, Outcome::Vacant) {
                return Err(Error::Busy);
            }
            let generation = local.position.next_generation().ok_or(Error::Exhausted)?;
            local.position.advance(generation, Outcome::Pending(deck));
            Ok(self.issued(&local.position, deck))
        })
    }

    pub(crate) fn while_admitting<R>(
        &self,
        action: impl FnOnce() -> Result<R, Error>,
    ) -> Result<R, Error> {
        let resident = self.0.try_borrow().map_err(|_| Error::Busy)?;
        let original = resident.as_ref().ok_or(Error::Gone)?;
        if original.closing {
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
        if self.reservation(&original.position) != Some(id) {
            return Err(Error::Gone);
        }
        action()
    }

    pub fn cancel_reservation(&self, id: LinkId) -> Result<(), Error> {
        let mut inner = self.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let local = inner.as_mut().ok_or(Error::Gone)?;
        if self.reservation(&local.position) != Some(id) {
            return Err(Error::Gone);
        }
        local.position.state = Outcome::Vacant;
        Ok(())
    }

    /// Check a proposed firmware route against the original physical controls
    /// before permitting an owner to change the topology. A widening or
    /// mismatch closes new admission. The owner must keep the original routes
    /// in force until all commands have drained and the controls are reclaimed.
    pub fn recheck_topology(&self, route: Route<'_, '_>) -> Result<(), Error> {
        let mut inner = self.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let local = inner.as_mut().ok_or(Error::Gone)?;
        if local.closing {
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
        let inner = self.0.try_borrow().map_err(|_| Error::Busy)?;
        Ok(self.current(&inner.as_ref().ok_or(Error::Gone)?.position))
    }

    /// Close the original source association. The device worker advances the
    /// original native command even if the initiating caller leaves.
    pub fn begin_unbind(&self, original: RequesterAssociation) -> Result<(), Error> {
        let mut local = self.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let resident = local.as_mut().ok_or(Error::Gone)?;
        self.retained(&mut resident.position, original)?.close();
        Ok(())
    }

    /// Recover the original independent controls only after the last binding
    /// has returned its exact tree. Reclamation permanently closes this slot.
    pub fn reclaim<C: SourceProvider>(&self) -> Result<RequesterControl<C>, Error> {
        let mut local = self.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let resident = local.as_ref().ok_or(Error::Gone)?;
        if resident.peer.is_some()
            || resident.guarded_nest.is_some()
            || !matches!(resident.position.state, Outcome::Vacant)
            || resident.command.is_some()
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
        deck: DeckId,
        permit: HoldingAccess<DeckPermit>,
        source: &'static RequesterSlot,
        pscid: u32,
        mode: TurnMode,
    ) -> Result<RequesterAssociation, Error> {
        self.bind_stopped(deck, permit, source, pscid, false, None, None, mode)
    }

    /// Keep the original BindRequester grant registered through native
    /// withdrawal. Closing any ancestor also withdraws a late installation.
    pub fn bind_requester_continuous(
        &mut self,
        deck: DeckId,
        permit: HoldingAccess<DeckPermit>,
        source: &'static RequesterSlot,
        pscid: u32,
        mode: TurnMode,
    ) -> Result<RequesterAssociation, Error> {
        self.bind_stopped(deck, permit, source, pscid, true, None, None, mode)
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
        self.bind_stopped(id.deck(), permit, source, pscid, true, Some(id), None, mode)
    }

    pub fn bind_reserved_requester(
        &mut self,
        view: ViewId,
        permit: HoldingAccess<DeckPermit>,
        source: &'static RequesterSlot,
        reservation: LinkId,
        pscid: u32,
        mode: TurnMode,
    ) -> Result<RequesterAssociation, Error> {
        if reservation.deck != view.deck() || reservation.source != source.id() {
            return Err(Error::Scope);
        }
        self.bind_stopped(
            view.deck(),
            permit,
            source,
            pscid,
            true,
            Some(view),
            Some(reservation),
            mode,
        )
    }

    fn bind_stopped(
        &mut self,
        deck: DeckId,
        permit: HoldingAccess<DeckPermit>,
        source: &'static RequesterSlot,
        pscid: u32,
        continuous: bool,
        view: Option<ViewId>,
        reservation: Option<LinkId>,
        mode: TurnMode,
    ) -> Result<RequesterAssociation, Error> {
        if deck != self.deck() {
            return Err(Error::Scope);
        }
        let mut inner = source.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let local = inner.as_mut().ok_or(Error::Gone)?;
        if local.guarded_nest.is_some_and(|id| id != deck.nest()) {
            return Err(Error::Busy);
        }
        if local.closing {
            return Err(Error::Shut);
        }
        if source.reservation(&local.position) != reservation {
            return Err(Error::Gone);
        }
        if local.position.state.ready().is_some() {
            return Err(Error::Busy);
        }
        let association = match reservation {
            Some(original) => original,
            None => LinkId {
                deck,
                source: source.id(),
                generation: local.position.next_generation().ok_or(Error::Exhausted)?,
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
        let logical = DeckLocator::candidate(nesting.slot, deck);
        let views = logical.deck_views::<1>(source.qualification())?;
        if deck != self.deck() {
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
            if grant.id != deck || !grant.rights.contains(DeckOperation::Associate) {
                return Err(Error::Scope);
            }
            views.refresh_for_single_source(logical, held, view, association)?;
            let state = held.access(nesting.state()).expect("original Nest");
            if state.deck_links(deck)?.next().is_some() {
                return Err(Error::Busy);
            }
            if state.nest(deck.nest())?.phase != Phase::Living {
                return Err(Error::Shut);
            }
            if local.guarded_nest.is_some()
                && !view.is_some_and(|id| state.has_view_exclusion(source.id(), id))
            {
                return Err(Error::Busy);
            }
            if state.deck(deck)?.phase() != Phase::Living {
                return Err(Error::Shut);
            }
            self.check(state)?;
            let relation_slot = state.prepare_link()?;
            let edge = if continuous {
                let target = NestId::use_target::<LinkId>(Key::new(
                    deck.nest(),
                    deck.directory_position().slot(),
                    deck.directory_position().generation(),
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
            if work.only().original() != view {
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
            let active = Association {
                deck,
                binding,
                projection: view.map(|id| id.positions(deck)),
                activity: Activity::Open,
            };
            if reservation.is_some() {
                local.position.state.resolve(active);
            } else {
                local
                    .position
                    .advance(association.generation, Outcome::Ready(active));
            }
            Ok(original)
        })?
    }

    /// Observe one native command or start withdrawal. Closing either the
    /// Deck or its parent forces withdrawal even if publication was late.
    pub fn advance_requester(
        &mut self,
        original: RequesterAssociation,
        source: &'static RequesterSlot,
        mode: TurnMode,
    ) -> Result<RequesterProgress, Error> {
        if original.deck() != self.deck() {
            return Err(Error::Scope);
        }
        let mut inner = source.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let local = inner.as_mut().ok_or(Error::Gone)?;
        let primary = source.retained(&mut local.position, original)?;
        let view = primary.view();
        let deck = original.deck();
        let nesting = self.locator();
        // An accepted aperture belongs to exactly one preclaimed device
        // request. Keep its driver, tree and data exposure until all effects
        // settle, including an uncertain enable or a partial submission.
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
            .acquire(|state| state.link(original.id()).map(|(_, member)| member.grant()))??;
        let admission = view.map(|id| nesting.view_admission(id)).transpose()?;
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
            let parent = state.nest(deck.nest())?.phase;
            let (relation_slot, member) = state.link(original.id())?;
            if member.grant() != grant {
                return Err(Error::Scope);
            }

            let deck_open = state.deck(deck)?.phase() == Phase::Living;
            self.check(state)?;
            let Material {
                native: custody,
                effects: work,
                ..
            } = &mut self.payload;
            if work.only().original() != view {
                return Err(Error::Scope);
            }
            let binding = custody.binding().ok_or(Error::State)?;
            assert_eq!(binding, original.binding);
            let association = local
                .position
                .state
                .ready_mut()
                .expect("checked source association");
            if !scope_open
                || !projected
                || !open
                || member.closing
                || parent != Phase::Living
                || !deck_open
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
                    local.position.state = Outcome::Vacant;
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
        view: ViewId,
        source: &'static RequesterSlot,
    ) -> Result<Exclusion, Error> {
        if view.memo().nest() != self.id() {
            return Err(Error::Scope);
        }
        let deck = view.deck();
        if deck != self.deck() {
            return Err(Error::Scope);
        }
        let material = &self.payload;
        if !material.native.is_idle() || material.effects.only().retained(view).is_err() {
            return Err(Error::State);
        }
        let mut local = source.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let local = local.as_mut().ok_or(Error::Gone)?;
        if let Some(peer) = &mut local.peer
            && !peer.stopped()?
        {
            return Err(Error::Busy);
        }
        if local.position.state.ready().is_some()
            || local.guarded_nest.is_some_and(|id| id != self.id())
            || local.closing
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
            if state.nest(self.id())?.phase != Phase::Living
                || state.deck(deck)?.phase() != Phase::Living
            {
                return Err(Error::Shut);
            }
            if state.has_view_exclusion(source.id(), view) {
                return Err(Error::Busy);
            }
            let range =
                state.exclusion_range(view, source.id(), source.reservation(&local.position))?;
            let position = state.vacant_exclusion()?;
            let duty = Exclusion {
                view,
                range,
                source: source.id(),
            };
            state.publish_exclusion(position, duty);
            local.guarded_nest = Some(self.id());
            Ok(duty)
        })?
    }
}

impl NestStorage {
    /// Recheck the exact stopped native source after original leaf removal.
    /// The Memo, data or table tree may already have been returned.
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
        if local.guarded_nest != Some(duty.view.memo().nest()) {
            return Err(Error::Gone);
        }
        if let Some(peer) = &mut local.peer
            && !peer.stopped()?
        {
            return Err(Error::Busy);
        }
        if local.position.state.ready().is_some()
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
