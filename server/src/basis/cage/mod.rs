//! Independently live internal handle namespaces and their preallocated receivers.

use core::{
    ptr,
    sync::atomic::{AtomicUsize, Ordering},
};

use crate::metal::{
    identity::treaty::Generation,
    memory::allocator::treaty::pool::{self, Occupied, Pool, Reservation},
    sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};

use super::pend::{
    DeliveryMode, ErasedHoldingRef, Error, HoldingPosition, Installation, PositionAccess,
    PositionRef, RootHolding, RootRevoker, RootSlot,
};

const HANDLES: usize = 4;
const RECEIVES: usize = 4;
const BINDINGS: usize = 16;
const BORROWS: usize = 16;
const SUPPLIED_HANDLES: usize = 2;
const SUPPLIED_RECEIVES: usize = 2;
const SUPPLIED_BINDINGS: usize = 4;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    Vacant,
    Live,
    Shutting,
}

struct HandlePosition {
    holding: HoldingPosition,
    reserved: bool,
}

impl HandlePosition {
    const EMPTY: Self = Self {
        holding: HoldingPosition::EMPTY,
        reserved: false,
    };
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LocalHandle {
    space: CageId,
    slot: usize,
    generation: Generation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LocalReceive {
    space: CageId,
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
    observer: Option<CageBindingRef>,
    state: ReceiveState,
}

struct BindingPosition {
    generation: Option<Generation>,
    active: bool,
}

/// A bounded set of additional identity positions. One such segment may
/// be supplied to each Cage generation from its original typed Pool.
pub struct Segment(Tables<SUPPLIED_HANDLES, SUPPLIED_RECEIVES, SUPPLIED_BINDINGS>);

const _: () = assert!(core::mem::size_of::<Segment>() <= pool::VALUE_BYTES);

struct Tables<const H: usize, const R: usize, const B: usize> {
    binding_slots: [BindingPosition; B],
    handles: [HandlePosition; H],
    receives: [ReceivePosition; R],
}

impl<const H: usize, const R: usize, const B: usize> Tables<H, R, B> {
    const EMPTY: Self = Self {
        binding_slots: [const {
            BindingPosition {
                generation: None,
                active: false,
            }
        }; B],
        handles: [const { HandlePosition::EMPTY }; H],
        receives: [const {
            ReceivePosition {
                generation: None,
                observer: None,
                state: ReceiveState::Vacant,
            }
        }; R],
    };
}

struct State {
    generation: Option<Generation>,
    phase: Phase,
    bindings: usize,
    resident: Tables<HANDLES, RECEIVES, BINDINGS>,
    supplied: Option<Occupied<'static, 'static, Segment>>,
    preparing: Option<Reservation<'static, 'static, Segment>>,
    closing_at: usize,
}

impl State {
    const EMPTY: Self = Self {
        generation: None,
        phase: Phase::Vacant,
        bindings: 0,
        resident: Tables::EMPTY,
        supplied: None,
        preparing: None,
        closing_at: 0,
    };

    fn handle_positions(&mut self) -> impl Iterator<Item = &mut HandlePosition> {
        self.resident.handles.iter_mut().chain(
            self.supplied
                .iter_mut()
                .flat_map(|segment| segment.get_mut().0.handles.iter_mut()),
        )
    }

    fn receive_positions(&mut self) -> impl Iterator<Item = &mut ReceivePosition> {
        self.resident.receives.iter_mut().chain(
            self.supplied
                .iter_mut()
                .flat_map(|segment| segment.get_mut().0.receives.iter_mut()),
        )
    }

    fn binding_positions(&mut self) -> impl Iterator<Item = &mut BindingPosition> {
        self.resident.binding_slots.iter_mut().chain(
            self.supplied
                .iter_mut()
                .flat_map(|segment| segment.get_mut().0.binding_slots.iter_mut()),
        )
    }

    fn receive_capacity(&self) -> usize {
        RECEIVES + SUPPLIED_RECEIVES * usize::from(self.supplied.is_some())
    }

    fn live(&self) -> Result<(), Error> {
        match self.phase {
            Phase::Live => Ok(()),
            Phase::Shutting => Err(Error::Revoked),
            Phase::Vacant => Err(Error::Receiver),
        }
    }

    fn handle(&mut self, id: LocalHandle) -> Result<&mut HandlePosition, Error> {
        let original = self
            .handle_positions()
            .nth(id.slot)
            .ok_or(Error::Receiver)?;
        if original.holding.generation() != Some(id.generation) {
            return Err(Error::Receiver);
        }
        Ok(original)
    }

    fn receive(&mut self, id: LocalReceive) -> Result<&mut ReceiveState, Error> {
        Ok(&mut self.receipt(id)?.state)
    }

    fn receipt(&mut self, id: LocalReceive) -> Result<&mut ReceivePosition, Error> {
        let original = self
            .receive_positions()
            .nth(id.slot)
            .ok_or(Error::Receiver)?;
        if original.generation != Some(id.generation) {
            return Err(Error::Receiver);
        }
        Ok(original)
    }

    fn has_binding(&self, binding: CageBindingRef) -> bool {
        let slot = self.resident.binding_slots.get(binding.slot).or_else(|| {
            let index = binding.slot.checked_sub(BINDINGS)?;
            self.supplied.as_ref()?.get().0.binding_slots.get(index)
        });
        slot.is_some_and(|slot| slot.generation == Some(binding.generation) && slot.active)
    }

    fn holding(&mut self, cage: CageRef, id: LocalHandle) -> Result<ErasedHoldingRef, Error> {
        self.handle(id)?
            .holding
            .observe(cage.position(id.slot))
            .ok_or(Error::Receiver)
    }
}

impl State {
    fn reserve(
        &mut self,
        space: CageId,
        observer: Option<CageBindingRef>,
    ) -> Result<LocalReceive, Error> {
        self.live()?;
        let (slot, generation) = self
            .receive_positions()
            .enumerate()
            .filter(|(_, entry)| matches!(entry.state, ReceiveState::Vacant))
            .find_map(|(slot, entry)| {
                Generation::next(entry.generation).map(|generation| (slot, generation))
            })
            .ok_or(Error::Capacity)?;
        let (handle_slot, handle_position, handle_generation) = self
            .handle_positions()
            .enumerate()
            .filter(|(_, entry)| !entry.reserved)
            .find_map(|(slot, entry)| {
                let generation = entry.holding.next_generation().ok()?;
                Some((slot, entry, generation))
            })
            .ok_or(Error::Capacity)?;
        let handle = LocalHandle {
            space,
            slot: handle_slot,
            generation: handle_generation,
        };
        handle_position.holding.reserve(handle_generation);
        handle_position.reserved = true;
        *self
            .receive_positions()
            .nth(slot)
            .expect("preflighted receive") = ReceivePosition {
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
        observer: Option<CageBindingRef>,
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

    fn cancel(
        &mut self,
        receive: LocalReceive,
        observer: Option<CageBindingRef>,
    ) -> Result<Cancel, Error> {
        let receipt = self.receipt(receive)?;
        if receipt.observer != observer {
            return Err(Error::Receiver);
        }
        match receipt.state {
            ReceiveState::Reserved(handle) => {
                self.handle(handle)?.reserved = false;
                *self.receive(receive)? = ReceiveState::Cancelled;
            }
            ReceiveState::Delivered(_) => return Ok(Cancel::Delivered),
            ReceiveState::Cancelled => {}
            ReceiveState::Vacant => return Err(Error::Receiver),
        }
        Ok(Cancel::Cancelled)
    }

    fn forget(
        &mut self,
        receive: LocalReceive,
        observer: Option<CageBindingRef>,
    ) -> Result<(), Error> {
        let receipt = self.receipt(receive)?;
        if receipt.observer != observer {
            return Err(Error::Receiver);
        }
        match receipt.state {
            ReceiveState::Vacant => return Err(Error::Receiver),
            ReceiveState::Reserved(_) => return Err(Error::Protection),
            ReceiveState::Delivered(_) | ReceiveState::Cancelled => {}
        }
        self.receipt(receive)?.state = ReceiveState::Vacant;
        Ok(())
    }

    /// The internal Unit audience has one exact binding and no reissue or
    /// delegation path. Owner-held receipts have no automatic expiry proof.
    fn retire_abandoned_receive(&mut self) -> bool {
        let retired = self
            .resident
            .receives
            .iter()
            .chain(
                self.supplied
                    .iter()
                    .flat_map(|segment| segment.get().0.receives.iter()),
            )
            .position(|receipt| {
                matches!(
                    receipt.state,
                    ReceiveState::Delivered(_) | ReceiveState::Cancelled
                ) && receipt
                    .observer
                    .is_some_and(|observer| !self.has_binding(observer))
            });
        if let Some(index) = retired {
            self.receive_positions()
                .nth(index)
                .expect("original receive")
                .state = ReceiveState::Vacant;
        }
        retired.is_some()
    }
}

/// Caller-owned resident storage. Only the trusted constructor can create a
/// fresh generation; all four receive and handle slots are prepaid here.
pub struct CageStorage {
    borrows: AtomicUsize,
    state: TurnLock<State>,
}

impl CageStorage {
    pub const fn new() -> Self {
        Self {
            borrows: AtomicUsize::new(0),
            state: TurnLock::new(State::EMPTY),
        }
    }

    pub fn create(&'static self) -> Result<CageOwner, Error> {
        self.state.acquire(|state| {
            if state.phase != Phase::Vacant {
                return Err(Error::Installed);
            }
            let generation = Generation::next(state.generation).ok_or(Error::Exhausted)?;
            *state = State::EMPTY;
            state.generation = Some(generation);
            state.phase = Phase::Live;
            Ok(CageOwner(CageRef {
                storage: self,
                generation,
            }))
        })?
    }

    /// Recover accepted closure from the original preallocated position.
    pub fn resume_close(&'static self) -> Result<Option<CageOwner>, Error> {
        Ok(self.state.acquire(|state| {
            (state.phase == Phase::Shutting).then(|| {
                CageOwner(CageRef {
                    storage: self,
                    generation: state.generation.expect("original closing space"),
                })
            })
        })?)
    }
}

impl PositionAccess for CageStorage {
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        let _ = plan.insert(&self.state);
    }

    fn position<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        epoch: Option<Generation>,
        index: usize,
    ) -> Result<&'a mut HoldingPosition, Error> {
        let state = held.access(&self.state).ok_or(Error::Protection)?;
        if state.generation != epoch || state.phase == Phase::Vacant {
            return Err(Error::Receiver);
        }
        Ok(&mut state
            .handle_positions()
            .nth(index)
            .ok_or(Error::Receiver)?
            .holding)
    }
}

impl Default for CageStorage {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CageId {
    storage: usize,
    generation: Generation,
}

/// An exact locator, without a binding or a counted temporary access.
#[derive(Clone, Copy)]
pub struct CageRef {
    storage: &'static CageStorage,
    generation: Generation,
}

impl PartialEq for CageRef {
    fn eq(&self, other: &Self) -> bool {
        ptr::eq(self.storage, other.storage) && self.generation == other.generation
    }
}
impl Eq for CageRef {}

impl CageRef {
    pub fn id(self) -> CageId {
        CageId {
            storage: ptr::from_ref(self.storage).addr(),
            generation: self.generation,
        }
    }

    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        self.storage.plan(plan);
    }

    fn position(self, index: usize) -> PositionRef {
        PositionRef::new(self.storage, Some(self.generation), index)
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

    pub(crate) fn bind(self, held: &mut TurnAccess<'_>) -> Result<CageBinding, Error> {
        let state = self.locked(held)?;
        state.live()?;
        let (slot, position, generation) = state
            .binding_positions()
            .enumerate()
            .filter(|(_, position)| !position.active)
            .find_map(|(slot, position)| {
                Generation::next(position.generation).map(|generation| (slot, position, generation))
            })
            .ok_or(Error::Capacity)?;
        position.generation = Some(generation);
        position.active = true;
        state.bindings += 1;
        Ok(CageBinding(CageBindingRef {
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

    fn return_segment(
        self,
        pool: &'static Pool<'static, Segment>,
        mode: TurnMode,
    ) -> Result<CloseProgress, Error> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.plan(&mut plan);
        let _ = pool.plan(&mut plan);
        plan.acquire(mode, |held| {
            let original = self
                .locked(held)?
                .supplied
                .take()
                .expect("original segment");
            assert!(ptr::eq(original.pool(), pool));
            if let Err((original, error)) = original.release_trivial_held(held) {
                self.locked(held)?.supplied = Some(original);
                return Err(Error::Pool(error));
            }
            self.locked(held)?.phase = Phase::Vacant;
            Ok(CloseProgress::Retired)
        })?
    }

    fn check_binding(self, state: &State, binding: CageBindingRef) -> Result<(), Error> {
        if binding.reference != self || !state.has_binding(binding) {
            return Err(Error::Receiver);
        }
        Ok(())
    }

    fn source_state<'a>(
        self,
        held: &'a mut TurnAccess<'_>,
        observer: Option<CageBindingRef>,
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
        binding: Option<CageBindingRef>,
    ) -> Result<RootHolding<Permit>, Error> {
        if handle.space != self.id() {
            return Err(Error::Receiver);
        }
        let state = self.source_state(held, binding)?;
        state.holding(self, handle)?.typed().ok_or(Error::Receiver)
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
                holding: state.holding(self, handle)?,
            })
        })?
    }

    pub(crate) fn reserve_bound(
        self,
        held: &mut TurnAccess<'_>,
        binding: CageBindingRef,
    ) -> Result<LocalReceive, Error> {
        let state = self.source_state(held, Some(binding))?;
        state.reserve(self.id(), Some(binding))
    }

    pub(crate) fn result_bound(
        self,
        held: &mut TurnAccess<'_>,
        binding: CageBindingRef,
        receive: LocalReceive,
    ) -> Result<Option<LocalHandle>, Error> {
        if receive.space != self.id() {
            return Err(Error::Receiver);
        }
        self.source_state(held, Some(binding))?
            .result(receive, Some(binding))
    }

    pub(crate) fn cancel_bound(
        self,
        held: &mut TurnAccess<'_>,
        binding: CageBindingRef,
        receive: LocalReceive,
    ) -> Result<Cancel, Error> {
        if receive.space != self.id() {
            return Err(Error::Receiver);
        }
        self.source_state(held, Some(binding))?
            .cancel(receive, Some(binding))
    }

    pub(crate) fn forget_bound(
        self,
        held: &mut TurnAccess<'_>,
        binding: CageBindingRef,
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
    reference: CageRef,
    handle: LocalHandle,
    holding: ErasedHoldingRef,
}

impl HandleRelease {
    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) {
        self.reference.plan(plan);
        self.holding.plan_release(plan);
    }

    pub(crate) fn settle(
        self,
        held: &mut TurnAccess<'_>,
        binding: Option<CageBindingRef>,
    ) -> Result<(), Error> {
        let reference = self.reference;
        let state = reference.locked(held)?;
        if let Some(binding) = binding {
            reference.check_binding(state, binding)?;
        }
        if state.holding(reference, self.handle)? != self.holding {
            return Err(Error::Receiver);
        }
        self.holding.release(held)
    }
}

pub(crate) struct CageBinding(CageBindingRef);

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct CageBindingRef {
    reference: CageRef,
    slot: usize,
    generation: Generation,
}

impl CageBinding {
    pub(crate) fn reference(&self) -> CageRef {
        self.0.reference
    }

    pub(crate) fn proof(&self) -> CageBindingRef {
        self.0
    }

    pub(crate) fn release(self, held: &mut TurnAccess<'_>) {
        let binding = self.0;
        let state = binding
            .reference
            .locked(held)
            .expect("original bound space");
        assert!(state.has_binding(binding));
        state
            .binding_positions()
            .nth(binding.slot)
            .expect("original binding")
            .active = false;
        state.bindings -= 1;
    }
}

struct SpaceBorrow(&'static AtomicUsize);

impl Drop for SpaceBorrow {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

pub struct CageOwner(CageRef);

impl CageOwner {
    pub fn reference(&self) -> CageRef {
        self.0
    }

    /// Publish additional Handle, Receive and Binding positions from an
    /// already funded typed Pool. Ordinary reservations never grow the Cage.
    pub fn supply(
        &self,
        pool: &'static Pool<'static, Segment>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let reference = self.0;
        let segment = Segment(Tables::EMPTY);
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        reference.plan(&mut plan);
        let _ = pool.plan(&mut plan);
        plan.acquire(mode, |held| {
            let state = reference.locked(held)?;
            state.live()?;
            if state.supplied.is_some() {
                return Err(Error::Capacity);
            }
            pool.reserve_held(held, &reference.storage.state, |state| &mut state.preparing)
                .map_err(Error::Pool)?;
            let original = reference
                .locked(held)?
                .preparing
                .take()
                .expect("original allocation");
            let prepared = original.initialize(segment);
            assert!(
                prepared
                    .publish_held(held, &reference.storage.state, |state| &mut state.supplied)
                    .is_ok()
            );
            Ok(())
        })?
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

    pub fn cancel(&self, receive: LocalReceive) -> Result<Cancel, Error> {
        let reference = self.0;
        if receive.space != reference.id() {
            return Err(Error::Receiver);
        }
        reference.storage.state.acquire(|state| {
            reference.check(state)?;
            state.cancel(receive, None)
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
            let receive_capacity = state.receive_capacity();
            let receive = state.receive_positions().nth(cursor);
            if let Some(receive) = receive {
                if let ReceiveState::Reserved(handle) = receive.state {
                    receive.state = ReceiveState::Cancelled;
                    state.handle(handle)?.reserved = false;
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
            let slot = cursor - receive_capacity;
            let position = state.handle_positions().nth(slot);
            if let Some(position) = position {
                if let Some(holding) = position.holding.observe(reference.position(slot)) {
                    return Ok(CloseStep::Release(HandleRelease {
                        reference,
                        handle: LocalHandle {
                            space: reference.id(),
                            slot,
                            generation: position.holding.generation().expect("original handle"),
                        },
                        holding,
                    }));
                }
            } else {
                if state
                    .receive_positions()
                    .any(|entry| !matches!(entry.state, ReceiveState::Vacant))
                {
                    return Ok(CloseStep::Pending);
                }
                if let Some(segment) = state.supplied.as_ref() {
                    return Ok(CloseStep::ReturnSegment(segment.pool()));
                }
                state.phase = Phase::Vacant;
                return Ok(CloseStep::Retired);
            }
            state.closing_at += 1;
            Ok(CloseStep::Pending)
        })??;
        let release = match pending {
            CloseStep::Pending => return Ok(CloseProgress::Pending),
            CloseStep::Retired => return Ok(CloseProgress::Retired),
            CloseStep::ReturnSegment(pool) => return reference.return_segment(pool, mode),
            CloseStep::Release(release) => release,
        };
        let mut work = TurnWorkspace::<3>::new();
        let mut plan = work.plan();
        release.plan(&mut plan);
        let handle = release.handle;
        plan.acquire(mode, |held| {
            let state = reference.locked(held)?;
            if state.closing_at != state.receive_capacity() + handle.slot
                || state.handle(handle)?.holding.is_vacant()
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
    ReturnSegment(&'static Pool<'static, Segment>),
    Retired,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cancel {
    Cancelled,
    Delivered,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CloseProgress {
    Pending,
    Retired,
}

pub(crate) struct Delivery {
    reference: CageRef,
    receive: LocalReceive,
    handle: LocalHandle,
}

impl Delivery {
    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) {
        self.reference.plan(plan);
    }

    fn check(&self, held: &mut TurnAccess<'_>) -> Result<Installation, Error> {
        let state = self.reference.locked(held)?;
        state.live()?;
        if !matches!(*state.receive(self.receive)?, ReceiveState::Reserved(handle) if handle == self.handle)
            || !state.handle(self.handle)?.reserved
        {
            return Err(Error::Receiver);
        }
        self.reference
            .position(self.handle.slot)
            .reserved(held, self.handle.generation)
    }

    pub(crate) fn deliver<Permit: Copy + Send>(
        self,
        held: &mut TurnAccess<'_>,
        source: RootHolding<Permit>,
        mode: DeliveryMode,
    ) -> Result<LocalHandle, Error> {
        let destination = self.check(held)?;
        source.deliver_to(held, destination, mode)?;
        Ok(self.publish(held))
    }

    pub(crate) fn derive<Permit: Copy + Send>(
        self,
        held: &mut TurnAccess<'_>,
        source: RootHolding<Permit>,
        storage: &'static RootSlot<Permit>,
        narrowed: Permit,
    ) -> Result<(LocalHandle, RootRevoker), Error> {
        let destination = self.check(held)?;
        let (_, revoker) = source.derive_into(held, storage, destination, narrowed)?;
        Ok((self.publish(held), revoker))
    }

    fn publish(self, held: &mut TurnAccess<'_>) -> LocalHandle {
        let state = self.reference.locked(held).expect("preflighted live cage");
        state
            .handle(self.handle)
            .expect("preflighted handle")
            .reserved = false;
        *state.receive(self.receive).expect("preflighted receive") =
            ReceiveState::Delivered(self.handle);
        self.handle
    }
}
