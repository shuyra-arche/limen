//! Independently live internal handle namespaces and their preallocated receivers.

use core::{
    marker::PhantomData,
    ptr,
    sync::atomic::{AtomicUsize, Ordering},
};

use crate::{
    basis::{execution::Current, flat::FlatPermit, nest::NestReserve},
    metal::{
        identity::treaty::Generation,
        sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
    },
};

use super::{Error, RootHolding, RootSlot};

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
    Held(SpaceHolding),
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum SpaceHolding {
    Reserve(RootHolding<NestReserve>),
    Maintain(RootHolding<FlatPermit>),
}

impl SpaceHolding {
    fn plan_release(self, plan: &mut TurnPlan<'_, '_>) {
        match self {
            Self::Reserve(holding) => holding.plan_release(plan),
            Self::Maintain(holding) => holding.plan_release(plan),
        }
    }

    fn release(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        match self {
            Self::Reserve(holding) => holding.release_locked(held),
            Self::Maintain(holding) => holding.release_locked(held),
        }
    }
}

/// A supported type of real, preallocated local receiving position.
pub(crate) trait SpacePermit: Copy + 'static {
    fn receiver(storage: &'static PendSpaceStorage, slot: usize) -> &'static RootSlot<Self>;
    fn pack(holding: RootHolding<Self>) -> SpaceHolding;
    fn unpack(holding: SpaceHolding) -> Option<RootHolding<Self>>;
}

impl SpacePermit for NestReserve {
    fn receiver(storage: &'static PendSpaceStorage, slot: usize) -> &'static RootSlot<Self> {
        &storage.reserves[slot]
    }
    fn pack(holding: RootHolding<Self>) -> SpaceHolding {
        SpaceHolding::Reserve(holding)
    }
    fn unpack(holding: SpaceHolding) -> Option<RootHolding<Self>> {
        match holding {
            SpaceHolding::Reserve(original) => Some(original),
            _ => None,
        }
    }
}

impl SpacePermit for FlatPermit {
    fn receiver(storage: &'static PendSpaceStorage, slot: usize) -> &'static RootSlot<Self> {
        &storage.maintenance[slot]
    }
    fn pack(holding: RootHolding<Self>) -> SpaceHolding {
        SpaceHolding::Maintain(holding)
    }
    fn unpack(holding: SpaceHolding) -> Option<RootHolding<Self>> {
        match holding {
            SpaceHolding::Maintain(original) => Some(original),
            _ => None,
        }
    }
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
    state: ReceiveState,
}

struct State {
    generation: Option<Generation>,
    phase: Phase,
    bindings: usize,
    handles: [HandlePosition; HANDLES],
    receives: [ReceivePosition; RECEIVES],
    closing_at: usize,
}

impl State {
    const EMPTY: Self = Self {
        generation: None,
        phase: Phase::Vacant,
        bindings: 0,
        handles: [const {
            HandlePosition {
                generation: None,
                state: HandleState::Vacant,
            }
        }; HANDLES],
        receives: [const {
            ReceivePosition {
                generation: None,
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
        let original = self.receives.get_mut(id.slot).ok_or(Error::Receiver)?;
        if original.generation != Some(id.generation) {
            return Err(Error::Receiver);
        }
        Ok(&mut original.state)
    }

    fn holding(&mut self, id: LocalHandle) -> Result<SpaceHolding, Error> {
        match *self.handle(id)? {
            HandleState::Held(original) => Ok(original),
            _ => Err(Error::Receiver),
        }
    }
}

/// Caller-owned resident storage. Only the trusted constructor can create a
/// fresh generation; all four receive and handle slots are prepaid here.
pub struct PendSpaceStorage {
    borrows: AtomicUsize,
    state: TurnLock<State>,
    reserves: [RootSlot<NestReserve>; HANDLES],
    maintenance: [RootSlot<FlatPermit>; HANDLES],
}

impl PendSpaceStorage {
    pub const fn new() -> Self {
        Self {
            borrows: AtomicUsize::new(0),
            state: TurnLock::new(State::EMPTY),
            reserves: [const { RootSlot::new() }; HANDLES],
            maintenance: [const { RootSlot::new() }; HANDLES],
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
        if state.bindings == BINDINGS {
            return Err(Error::Capacity);
        }
        state.bindings += 1;
        Ok(SpaceBinding(self))
    }

    pub(crate) fn unbind(self, held: &mut TurnAccess<'_>) {
        self.locked(held).expect("original bound space").bindings -= 1;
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

    fn release_locked(
        self,
        held: &mut TurnAccess<'_>,
        handle: LocalHandle,
        holding: SpaceHolding,
    ) -> Result<(), Error> {
        if self.locked(held)?.holding(handle)? != holding {
            return Err(Error::Receiver);
        }
        holding.release(held)?;
        *self.locked(held)?.handle(handle)? = HandleState::Vacant;
        Ok(())
    }
}

/// A source comes from the trusted owner of an open space or the exact
/// currently executing Unit's binding. The latter can use its existing slots
/// while the space closes. A bare space locator carries neither authority.
#[derive(Clone, Copy)]
pub struct SpaceSource<'current> {
    reference: PendSpaceRef,
    current: Option<&'current Current>,
}

impl<'current> SpaceSource<'current> {
    pub(crate) fn bound(reference: PendSpaceRef, current: &'current Current) -> Self {
        Self {
            reference,
            current: Some(current),
        }
    }

    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        self.reference.plan(plan);
        if let Some(current) = self.current {
            current.plan_pend_space(plan);
        }
    }

    fn origin(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        if let Some(current) = self.current {
            current.check_pend_space(held, self.reference)?;
        }
        Ok(())
    }

    fn admission<'a>(self, held: &'a mut TurnAccess<'_>) -> Result<&'a mut State, Error> {
        self.origin(held)?;
        let state = self.reference.locked(held)?;
        if self.current.is_none() {
            state.live()?;
        }
        Ok(state)
    }

    pub(crate) fn holding<Permit: SpacePermit>(
        self,
        handle: LocalHandle,
    ) -> Result<RootHolding<Permit>, Error> {
        if handle.space != self.reference.id() {
            return Err(Error::Receiver);
        }
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.plan(&mut plan);
        plan.acquire(TurnMode::Fast, |held| {
            Permit::unpack(self.admission(held)?.holding(handle)?).ok_or(Error::Receiver)
        })?
    }

    pub(crate) fn check_holding<Permit: SpacePermit>(
        self,
        held: &mut TurnAccess<'_>,
        handle: LocalHandle,
        original: RootHolding<Permit>,
    ) -> Result<(), Error> {
        let state = self.admission(held)?;
        if handle.space != self.reference.id() || state.holding(handle)? != Permit::pack(original) {
            return Err(Error::Receiver);
        }
        Ok(())
    }

    pub(crate) fn complete_transfer(self, held: &mut TurnAccess<'_>, handle: LocalHandle) {
        *self
            .reference
            .locked(held)
            .expect("preflighted source space")
            .handle(handle)
            .expect("preflighted source handle") = HandleState::Vacant;
    }

    /// Settle a local holding even if the namespace or branch is closed.
    pub fn release(self, handle: LocalHandle, mode: TurnMode) -> Result<(), Error> {
        let reference = self.reference;
        if handle.space != reference.id() {
            return Err(Error::Receiver);
        }
        let holding = reference.storage.state.acquire(|state| {
            reference.check(state)?;
            state.holding(handle)
        })??;
        let mut work = TurnWorkspace::<4>::new();
        let mut plan = work.plan();
        self.plan(&mut plan);
        holding.plan_release(&mut plan);
        plan.acquire(mode, |held| {
            self.origin(held)?;
            reference.release_locked(held, handle, holding)
        })?
    }
}

pub(crate) struct SpaceBinding(PendSpaceRef);

impl SpaceBinding {
    pub(crate) fn reference(&self) -> PendSpaceRef {
        self.0
    }
    pub(crate) fn release(self, held: &mut TurnAccess<'_>) {
        self.0.unbind(held);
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

    pub fn source(&self) -> SpaceSource<'_> {
        SpaceSource {
            reference: self.0,
            current: None,
        }
    }

    pub fn reserve(&self) -> Result<LocalReceive, Error> {
        let reference = self.0;
        reference.storage.state.acquire(|state| {
            reference.check(state)?;
            state.live()?;
            let (slot, position, generation) = state
                .receives
                .iter_mut()
                .enumerate()
                .filter(|(_, entry)| matches!(entry.state, ReceiveState::Vacant))
                .find_map(|(slot, entry)| {
                    Generation::next(entry.generation).map(|generation| (slot, entry, generation))
                })
                .ok_or(Error::Capacity)?;
            let (handle_slot, handle_position, handle_generation) = state
                .handles
                .iter_mut()
                .enumerate()
                .filter(|(_, entry)| matches!(entry.state, HandleState::Vacant))
                .find_map(|(slot, entry)| {
                    Generation::next(entry.generation).map(|generation| (slot, entry, generation))
                })
                .ok_or(Error::Capacity)?;
            let space = reference.id();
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
                state: ReceiveState::Reserved(handle),
            };
            Ok(LocalReceive {
                space,
                slot,
                generation,
            })
        })?
    }

    pub fn result(&self, receive: LocalReceive) -> Result<Option<LocalHandle>, Error> {
        let reference = self.0;
        if receive.space != reference.id() {
            return Err(Error::Receiver);
        }
        reference.storage.state.acquire(|state| {
            reference.check(state)?;
            match *state.receive(receive)? {
                ReceiveState::Delivered(handle) => Ok(Some(handle)),
                ReceiveState::Reserved(_) => Ok(None),
                ReceiveState::Cancelled => Err(Error::Revoked),
                ReceiveState::Vacant => Err(Error::Receiver),
            }
        })?
    }

    pub fn forget(&self, receive: LocalReceive) -> Result<(), Error> {
        let reference = self.0;
        if receive.space != reference.id() {
            return Err(Error::Receiver);
        }
        reference.storage.state.acquire(|state| {
            reference.check(state)?;
            match *state.receive(receive)? {
                ReceiveState::Vacant => return Err(Error::Receiver),
                ReceiveState::Reserved(handle) => {
                    *state.handle(handle)? = HandleState::Vacant;
                }
                ReceiveState::Delivered(_) | ReceiveState::Cancelled => {}
            }
            *state.receive(receive)? = ReceiveState::Vacant;
            Ok(())
        })?
    }

    pub(crate) fn delivery<Permit: SpacePermit>(
        &self,
        receive: LocalReceive,
    ) -> Result<Delivery<Permit>, Error> {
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
                permit: PhantomData,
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
                return Ok(CloseStep::Release(
                    LocalHandle {
                        space: reference.id(),
                        slot,
                        generation: position.generation.expect("original handle"),
                    },
                    holding,
                ));
            }
            state.closing_at += 1;
            Ok(CloseStep::Pending)
        })??;
        let (handle, holding) = match pending {
            CloseStep::Pending => return Ok(CloseProgress::Pending),
            CloseStep::Retired => return Ok(CloseProgress::Retired),
            CloseStep::Release(handle, holding) => (handle, holding),
        };
        let mut work = TurnWorkspace::<3>::new();
        let mut plan = work.plan();
        reference.plan(&mut plan);
        holding.plan_release(&mut plan);
        plan.acquire(mode, |held| {
            let state = reference.locked(held)?;
            if state.closing_at != RECEIVES + handle.slot
                || !matches!(*state.handle(handle)?, HandleState::Held(_))
            {
                return Ok(CloseProgress::Pending);
            }
            reference.release_locked(held, handle, holding)?;
            reference.locked(held)?.closing_at += 1;
            Ok(CloseProgress::Pending)
        })?
    }
}

enum CloseStep {
    Pending,
    Release(LocalHandle, SpaceHolding),
    Retired,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CloseProgress {
    Pending,
    Retired,
}

pub(crate) struct Delivery<Permit> {
    reference: PendSpaceRef,
    receive: LocalReceive,
    handle: LocalHandle,
    permit: PhantomData<Permit>,
}

impl<Permit: SpacePermit> Delivery<Permit> {
    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) {
        self.reference.plan(plan);
        self.receiver().plan(plan);
    }

    pub(crate) fn receiver(&self) -> &'static RootSlot<Permit> {
        Permit::receiver(self.reference.storage, self.handle.slot)
    }

    pub(crate) fn check(&self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let state = self.reference.locked(held)?;
        state.live()?;
        if !matches!(*state.receive(self.receive)?, ReceiveState::Reserved(handle) if handle == self.handle)
            || !matches!(*state.handle(self.handle)?, HandleState::Reserved)
        {
            return Err(Error::Receiver);
        }
        Ok(())
    }

    pub(crate) fn publish(
        self,
        held: &mut TurnAccess<'_>,
        holding: RootHolding<Permit>,
    ) -> LocalHandle {
        let state = self.reference.locked(held).expect("preflighted live space");
        *state.handle(self.handle).expect("preflighted handle") =
            HandleState::Held(Permit::pack(holding));
        *state.receive(self.receive).expect("preflighted receive") =
            ReceiveState::Delivered(self.handle);
        self.handle
    }
}
