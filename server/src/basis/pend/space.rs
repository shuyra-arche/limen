//! Independently live internal handle namespaces and their preallocated receivers.

use core::{
    ptr,
    sync::atomic::{AtomicUsize, Ordering},
};

use crate::metal::{
    identity::treaty::Generation,
    sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};

use super::{
    Error, RootHolding, RootRevoker, RootSlot,
    root::{LocalHolding, LocalReceiver},
};

const HANDLES: usize = 4;
const RECEIVES: usize = 4;
const BINDINGS: usize = 16;
const BORROWS: usize = 16;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    Vacant,
    Live,
    Shutting,
}

#[derive(Clone, Copy)]
enum HandleState {
    Vacant,
    Reserved,
    Held(LocalHolding),
}

struct HandlePosition {
    generation: Option<Generation>,
    state: HandleState,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LocalHandle {
    space: SpaceId,
    slot: usize,
    generation: Generation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LocalReceive {
    space: SpaceId,
    slot: usize,
    generation: Generation,
}

#[derive(Clone, Copy)]
enum ReceiveState {
    Vacant,
    Reserved(LocalHandle),
    Delivered(LocalHandle),
    Cancelled,
}

struct ReceivePosition {
    generation: Option<Generation>,
    observer: Option<SpaceBindingRef>,
    state: ReceiveState,
}

struct BindingPosition {
    generation: Option<Generation>,
    active: bool,
}

struct State {
    generation: Option<Generation>,
    phase: Phase,
    bindings: usize,
    binding_slots: [BindingPosition; BINDINGS],
    handles: [HandlePosition; HANDLES],
    receives: [ReceivePosition; RECEIVES],
    closing_at: usize,
}

impl State {
    const EMPTY: Self = Self {
        generation: None,
        phase: Phase::Vacant,
        bindings: 0,
        binding_slots: [const {
            BindingPosition {
                generation: None,
                active: false,
            }
        }; BINDINGS],
        handles: [const {
            HandlePosition {
                generation: None,
                state: HandleState::Vacant,
            }
        }; HANDLES],
        receives: [const {
            ReceivePosition {
                generation: None,
                observer: None,
                state: ReceiveState::Vacant,
            }
        }; RECEIVES],
        closing_at: 0,
    };

    fn live(&self) -> Result<(), Error> {
        match self.phase {
            Phase::Live => Ok(()),
            Phase::Shutting => Err(Error::Revoked),
            Phase::Vacant => Err(Error::Receiver),
        }
    }

    fn handle(&mut self, id: LocalHandle) -> Result<&mut HandleState, Error> {
        let original = self.handles.get_mut(id.slot).ok_or(Error::Receiver)?;
        if original.generation != Some(id.generation) {
            return Err(Error::Receiver);
        }
        Ok(&mut original.state)
    }

    fn receive(&mut self, id: LocalReceive) -> Result<&mut ReceiveState, Error> {
        Ok(&mut self.receipt(id)?.state)
    }

    fn receipt(&mut self, id: LocalReceive) -> Result<&mut ReceivePosition, Error> {
        let original = self.receives.get_mut(id.slot).ok_or(Error::Receiver)?;
        if original.generation != Some(id.generation) {
            return Err(Error::Receiver);
        }
        Ok(original)
    }

    fn has_binding(&self, binding: SpaceBindingRef) -> bool {
        let slot = &self.binding_slots[binding.slot];
        slot.generation == Some(binding.generation) && slot.active
    }

    fn holding(&mut self, id: LocalHandle) -> Result<LocalHolding, Error> {
        match *self.handle(id)? {
            HandleState::Held(original) => Ok(original),
            _ => Err(Error::Receiver),
        }
    }
}

impl State {
    fn reserve(
        &mut self,
        space: SpaceId,
        observer: Option<SpaceBindingRef>,
    ) -> Result<LocalReceive, Error> {
        self.live()?;
        let (slot, position, generation) = self
            .receives
            .iter_mut()
            .enumerate()
            .filter(|(_, entry)| matches!(entry.state, ReceiveState::Vacant))
            .find_map(|(slot, entry)| {
                Generation::next(entry.generation).map(|generation| (slot, entry, generation))
            })
            .ok_or(Error::Capacity)?;
        let (handle_slot, handle_position, handle_generation) = self
            .handles
            .iter_mut()
            .enumerate()
            .filter(|(_, entry)| matches!(entry.state, HandleState::Vacant))
            .find_map(|(slot, entry)| {
                Generation::next(entry.generation).map(|generation| (slot, entry, generation))
            })
            .ok_or(Error::Capacity)?;
        let handle = LocalHandle {
            space,
            slot: handle_slot,
            generation: handle_generation,
        };
        *handle_position = HandlePosition {
            generation: Some(handle_generation),
            state: HandleState::Reserved,
        };
        *position = ReceivePosition {
            generation: Some(generation),
            observer,
            state: ReceiveState::Reserved(handle),
        };
        Ok(LocalReceive {
            space,
            slot,
            generation,
        })
    }

    fn result(
        &mut self,
        receive: LocalReceive,
        observer: Option<SpaceBindingRef>,
    ) -> Result<Option<LocalHandle>, Error> {
        let receipt = self.receipt(receive)?;
        if receipt.observer != observer {
            return Err(Error::Receiver);
        }
        match receipt.state {
            ReceiveState::Delivered(handle) => Ok(Some(handle)),
            ReceiveState::Reserved(_) => Ok(None),
            ReceiveState::Cancelled => Err(Error::Revoked),
            ReceiveState::Vacant => Err(Error::Receiver),
        }
    }

    fn forget(
        &mut self,
        receive: LocalReceive,
        observer: Option<SpaceBindingRef>,
    ) -> Result<(), Error> {
        let receipt = self.receipt(receive)?;
        if receipt.observer != observer {
            return Err(Error::Receiver);
        }
        match receipt.state {
            ReceiveState::Vacant => return Err(Error::Receiver),
            ReceiveState::Reserved(handle) => *self.handle(handle)? = HandleState::Vacant,
            ReceiveState::Delivered(_) | ReceiveState::Cancelled => {}
        }
        self.receipt(receive)?.state = ReceiveState::Vacant;
        Ok(())
    }

    /// The internal Unit audience has one exact binding and no reissue or
    /// delegation path. Owner-held receipts have no automatic expiry proof.
    fn retire_abandoned_receive(&mut self) -> bool {
        let retired = self.receives.iter().position(|receipt| {
            matches!(
                receipt.state,
                ReceiveState::Delivered(_) | ReceiveState::Cancelled
            ) && receipt
                .observer
                .is_some_and(|observer| !self.has_binding(observer))
        });
        if let Some(index) = retired {
            self.receives[index].state = ReceiveState::Vacant;
        }
        retired.is_some()
    }
}

/// Caller-owned resident storage. Only the trusted constructor can create a
/// fresh generation; all four receive and handle slots are prepaid here.
pub struct PendSpaceStorage {
    borrows: AtomicUsize,
    state: TurnLock<State>,
    receivers: [LocalReceiver; HANDLES],
}

impl PendSpaceStorage {
    pub const fn new() -> Self {
        Self {
            borrows: AtomicUsize::new(0),
            state: TurnLock::new(State::EMPTY),
            receivers: [const { LocalReceiver::new() }; HANDLES],
        }
    }

    pub fn create(&'static self) -> Result<SpaceOwner, Error> {
        self.state.acquire(|state| {
            if state.phase != Phase::Vacant {
                return Err(Error::Installed);
            }
            let generation = Generation::next(state.generation).ok_or(Error::Exhausted)?;
            *state = State::EMPTY;
            state.generation = Some(generation);
            state.phase = Phase::Live;
            Ok(SpaceOwner(PendSpaceRef {
                storage: self,
                generation,
            }))
        })?
    }

    /// Recover accepted closure from the original preallocated position.
    pub fn resume_close(&'static self) -> Result<Option<SpaceOwner>, Error> {
        Ok(self.state.acquire(|state| {
            (state.phase == Phase::Shutting).then(|| {
                SpaceOwner(PendSpaceRef {
                    storage: self,
                    generation: state.generation.expect("original closing space"),
                })
            })
        })?)
    }
}

impl Default for PendSpaceStorage {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SpaceId {
    storage: usize,
    generation: Generation,
}

/// An exact locator, without a binding or a counted temporary access.
#[derive(Clone, Copy)]
pub struct PendSpaceRef {
    storage: &'static PendSpaceStorage,
    generation: Generation,
}

impl PartialEq for PendSpaceRef {
    fn eq(&self, other: &Self) -> bool {
        ptr::eq(self.storage, other.storage) && self.generation == other.generation
    }
}
impl Eq for PendSpaceRef {}

impl PendSpaceRef {
    pub fn id(self) -> SpaceId {
        SpaceId {
            storage: ptr::from_ref(self.storage).addr(),
            generation: self.generation,
        }
    }

    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        let _ = plan.insert(&self.storage.state);
    }

    fn check(self, state: &State) -> Result<(), Error> {
        if state.generation != Some(self.generation) || state.phase == Phase::Vacant {
            return Err(Error::Receiver);
        }
        Ok(())
    }

    fn locked<'a>(self, held: &'a mut TurnAccess<'_>) -> Result<&'a mut State, Error> {
        let state = held.access(&self.storage.state).ok_or(Error::Protection)?;
        self.check(state)?;
        Ok(state)
    }

    pub(crate) fn bind(self, held: &mut TurnAccess<'_>) -> Result<SpaceBinding, Error> {
        let state = self.locked(held)?;
        state.live()?;
        let (slot, position, generation) = state
            .binding_slots
            .iter_mut()
            .enumerate()
            .filter(|(_, position)| !position.active)
            .find_map(|(slot, position)| {
                Generation::next(position.generation).map(|generation| (slot, position, generation))
            })
            .ok_or(Error::Capacity)?;
        position.generation = Some(generation);
        position.active = true;
        state.bindings += 1;
        Ok(SpaceBinding(SpaceBindingRef {
            reference: self,
            slot,
            generation,
        }))
    }

    /// Retain the table for a scoped access. The scope must obey the
    /// trusted execution contract for guards and external borrows.
    pub fn with_borrow<R>(self, access: impl FnOnce() -> R) -> Result<R, Error> {
        let count = &self.storage.borrows;
        let _borrow = self.storage.state.acquire(|state| {
            self.check(state)?;
            state.live()?;
            if count.load(Ordering::Relaxed) == BORROWS {
                return Err(Error::References);
            }
            count.fetch_add(1, Ordering::Relaxed);
            Ok(SpaceBorrow(count))
        })??;
        Ok(access())
    }

    pub fn counts(self) -> Result<(usize, usize), Error> {
        self.storage.state.acquire(|state| {
            self.check(state)?;
            Ok((state.bindings, self.storage.borrows.load(Ordering::Acquire)))
        })?
    }

    fn check_binding(self, state: &State, binding: SpaceBindingRef) -> Result<(), Error> {
        if binding.reference != self || !state.has_binding(binding) {
            return Err(Error::Receiver);
        }
        Ok(())
    }

    fn source_state<'a>(
        self,
        held: &'a mut TurnAccess<'_>,
        observer: Option<SpaceBindingRef>,
    ) -> Result<&'a mut State, Error> {
        let state = self.locked(held)?;
        match observer {
            Some(binding) => self.check_binding(state, binding)?,
            None => state.live()?,
        }
        Ok(state)
    }

    pub(crate) fn holding<Permit: Copy>(
        self,
        held: &mut TurnAccess<'_>,
        handle: LocalHandle,
        binding: Option<SpaceBindingRef>,
    ) -> Result<RootHolding<Permit>, Error> {
        if handle.space != self.id() {
            return Err(Error::Receiver);
        }
        let state = self.source_state(held, binding)?;
        state.holding(handle)?.typed().ok_or(Error::Receiver)
    }

    pub(crate) fn complete_transfer(self, held: &mut TurnAccess<'_>, handle: LocalHandle) {
        *self
            .locked(held)
            .expect("preflighted source space")
            .handle(handle)
            .expect("preflighted source handle") = HandleState::Vacant;
    }

    pub(crate) fn prepare_release(self, handle: LocalHandle) -> Result<HandleRelease, Error> {
        if handle.space != self.id() {
            return Err(Error::Receiver);
        }
        self.storage.state.acquire(|state| {
            self.check(state)?;
            Ok(HandleRelease {
                reference: self,
                handle,
                holding: state.holding(handle)?,
            })
        })?
    }

    pub(crate) fn reserve_bound(
        self,
        held: &mut TurnAccess<'_>,
        binding: SpaceBindingRef,
    ) -> Result<LocalReceive, Error> {
        let state = self.source_state(held, Some(binding))?;
        state.reserve(self.id(), Some(binding))
    }

    pub(crate) fn result_bound(
        self,
        held: &mut TurnAccess<'_>,
        binding: SpaceBindingRef,
        receive: LocalReceive,
    ) -> Result<Option<LocalHandle>, Error> {
        if receive.space != self.id() {
            return Err(Error::Receiver);
        }
        self.source_state(held, Some(binding))?
            .result(receive, Some(binding))
    }

    pub(crate) fn forget_bound(
        self,
        held: &mut TurnAccess<'_>,
        binding: SpaceBindingRef,
        receive: LocalReceive,
    ) -> Result<(), Error> {
        if receive.space != self.id() {
            return Err(Error::Receiver);
        }
        self.source_state(held, Some(binding))?
            .forget(receive, Some(binding))
    }
}

pub(crate) struct HandleRelease {
    reference: PendSpaceRef,
    handle: LocalHandle,
    holding: LocalHolding,
}

impl HandleRelease {
    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) {
        self.reference.plan(plan);
        self.holding.plan_release(plan);
    }

    pub(crate) fn settle(
        self,
        held: &mut TurnAccess<'_>,
        binding: Option<SpaceBindingRef>,
    ) -> Result<(), Error> {
        let reference = self.reference;
        let state = reference.locked(held)?;
        if let Some(binding) = binding {
            reference.check_binding(state, binding)?;
        }
        if state.holding(self.handle)? != self.holding {
            return Err(Error::Receiver);
        }
        self.holding.release(held)?;
        reference.complete_transfer(held, self.handle);
        Ok(())
    }
}

pub(crate) struct SpaceBinding(SpaceBindingRef);

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct SpaceBindingRef {
    reference: PendSpaceRef,
    slot: usize,
    generation: Generation,
}

impl SpaceBinding {
    pub(crate) fn reference(&self) -> PendSpaceRef {
        self.0.reference
    }

    pub(crate) fn proof(&self) -> SpaceBindingRef {
        self.0
    }

    pub(crate) fn release(self, held: &mut TurnAccess<'_>) {
        let binding = self.0;
        let state = binding
            .reference
            .locked(held)
            .expect("original bound space");
        assert!(state.has_binding(binding));
        state.binding_slots[binding.slot].active = false;
        state.bindings -= 1;
    }
}

struct SpaceBorrow(&'static AtomicUsize);

impl Drop for SpaceBorrow {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

pub struct SpaceOwner(PendSpaceRef);

impl SpaceOwner {
    pub fn reference(&self) -> PendSpaceRef {
        self.0
    }

    /// Reserve a receipt with retained trusted-owner observation rights.
    pub fn reserve(&self) -> Result<LocalReceive, Error> {
        let reference = self.0;
        reference.storage.state.acquire(|state| {
            reference.check(state)?;
            state.reserve(reference.id(), None)
        })?
    }

    pub fn result(&self, receive: LocalReceive) -> Result<Option<LocalHandle>, Error> {
        let reference = self.0;
        if receive.space != reference.id() {
            return Err(Error::Receiver);
        }
        reference.storage.state.acquire(|state| {
            reference.check(state)?;
            state.result(receive, None)
        })?
    }

    pub fn forget(&self, receive: LocalReceive) -> Result<(), Error> {
        let reference = self.0;
        if receive.space != reference.id() {
            return Err(Error::Receiver);
        }
        reference.storage.state.acquire(|state| {
            reference.check(state)?;
            state.forget(receive, None)
        })?
    }

    pub(crate) fn delivery(&self, receive: LocalReceive) -> Result<Delivery, Error> {
        let reference = self.0;
        if receive.space != reference.id() {
            return Err(Error::Receiver);
        }
        reference.storage.state.acquire(|state| {
            reference.check(state)?;
            state.live()?;
            let ReceiveState::Reserved(handle) = *state.receive(receive)? else {
                return Err(Error::Receiver);
            };
            Ok(Delivery {
                reference,
                receive,
                handle,
            })
        })?
    }

    pub fn begin_close(&self) -> Result<(), Error> {
        self.0.storage.state.acquire(|state| {
            self.0.check(state)?;
            state.phase = Phase::Shutting;
            Ok(())
        })?
    }

    /// Process one handle, one receive record, or final reclamation. Busy
    /// leaves the original cursor and actual holdings available to a successor.
    pub fn advance_close(&self, mode: TurnMode) -> Result<CloseProgress, Error> {
        let reference = self.0;
        let pending = reference.storage.state.acquire(|state| {
            reference.check(state)?;
            if state.phase != Phase::Shutting {
                return Err(Error::Protection);
            }
            let cursor = state.closing_at;
            if let Some(receive) = state.receives.get(cursor) {
                if let ReceiveState::Reserved(handle) = receive.state {
                    *state.handle(handle)? = HandleState::Vacant;
                    state.receives[cursor].state = ReceiveState::Cancelled;
                }
                state.closing_at += 1;
                return Ok(CloseStep::Pending);
            }
            if state.retire_abandoned_receive() {
                return Ok(CloseStep::Pending);
            }
            if state.bindings != 0 || reference.storage.borrows.load(Ordering::Acquire) != 0 {
                return Ok(CloseStep::Pending);
            }
            let slot = cursor - RECEIVES;
            if slot >= HANDLES {
                if state
                    .receives
                    .iter()
                    .any(|entry| !matches!(entry.state, ReceiveState::Vacant))
                {
                    return Ok(CloseStep::Pending);
                }
                state.phase = Phase::Vacant;
                return Ok(CloseStep::Retired);
            }
            let position = &mut state.handles[slot];
            if let HandleState::Held(holding) = position.state {
                return Ok(CloseStep::Release(HandleRelease {
                    reference,
                    handle: LocalHandle {
                        space: reference.id(),
                        slot,
                        generation: position.generation.expect("original handle"),
                    },
                    holding,
                }));
            }
            state.closing_at += 1;
            Ok(CloseStep::Pending)
        })??;
        let release = match pending {
            CloseStep::Pending => return Ok(CloseProgress::Pending),
            CloseStep::Retired => return Ok(CloseProgress::Retired),
            CloseStep::Release(release) => release,
        };
        let mut work = TurnWorkspace::<3>::new();
        let mut plan = work.plan();
        release.plan(&mut plan);
        let handle = release.handle;
        plan.acquire(mode, |held| {
            let state = reference.locked(held)?;
            if state.closing_at != RECEIVES + handle.slot
                || !matches!(*state.handle(handle)?, HandleState::Held(_))
            {
                return Ok(CloseProgress::Pending);
            }
            release.settle(held, None)?;
            reference.locked(held)?.closing_at += 1;
            Ok(CloseProgress::Pending)
        })?
    }
}

enum CloseStep {
    Pending,
    Release(HandleRelease),
    Retired,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CloseProgress {
    Pending,
    Retired,
}

pub(crate) struct Delivery {
    reference: PendSpaceRef,
    receive: LocalReceive,
    handle: LocalHandle,
}

impl Delivery {
    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) {
        self.reference.plan(plan);
        self.receiver().plan(plan);
    }

    fn receiver(&self) -> &'static LocalReceiver {
        &self.reference.storage.receivers[self.handle.slot]
    }

    fn check(&self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let state = self.reference.locked(held)?;
        state.live()?;
        if !matches!(*state.receive(self.receive)?, ReceiveState::Reserved(handle) if handle == self.handle)
            || !matches!(*state.handle(self.handle)?, HandleState::Reserved)
        {
            return Err(Error::Receiver);
        }
        Ok(())
    }

    pub(crate) fn deliver<Permit: Copy + Send>(
        self,
        held: &mut TurnAccess<'_>,
        source: RootHolding<Permit>,
        transfer: bool,
    ) -> Result<LocalHandle, Error> {
        self.check(held)?;
        let holding = source.deliver_local(held, self.receiver(), transfer)?;
        Ok(self.publish(held, holding))
    }

    pub(crate) fn derive<Permit: Copy + Send>(
        self,
        held: &mut TurnAccess<'_>,
        source: RootHolding<Permit>,
        storage: &'static RootSlot<Permit>,
        narrowed: Permit,
    ) -> Result<(LocalHandle, RootRevoker<Permit>), Error> {
        self.check(held)?;
        let (holding, revoker) = source.derive_local(held, storage, self.receiver(), narrowed)?;
        Ok((self.publish(held, holding), revoker))
    }

    fn publish<Permit: Copy + Send>(
        self,
        held: &mut TurnAccess<'_>,
        holding: RootHolding<Permit>,
    ) -> LocalHandle {
        let state = self.reference.locked(held).expect("preflighted live space");
        *state.handle(self.handle).expect("preflighted handle") =
            HandleState::Held(LocalHolding::from_typed(holding));
        *state.receive(self.receive).expect("preflighted receive") =
            ReceiveState::Delivered(self.handle);
        self.handle
    }
}
