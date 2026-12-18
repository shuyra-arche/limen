//! Slot storage and the original rights to prepare, destroy, and release it.
mod reference;

pub(crate) use reference::StablePhase;
pub use reference::{
    Detached, ProjectedReference, REFERENCE_LIMIT, Reclamation, Reference, Stable, StableKey,
    StableLocator, StableOwner,
};

use core::{
    cell::UnsafeCell,
    mem::MaybeUninit,
    ptr::NonNull,
    sync::atomic::{AtomicUsize, Ordering},
};

use crate::utils::{
    index::Discovery,
    sync::treaty::{TurnAccess, TurnLock},
};

use super::{Directory, Error, GroupId, GroupRecord, Pool, SourceError};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum State {
    Free(Option<usize>),
    Reserved,
    Occupied,
    Published(Publication),
    Reclaiming,
    Destroyed(Completion),
}

const DESTROYED: usize = 1 << (usize::BITS - 1);
const PUBLISHED: usize = DESTROYED >> 1;

/// Non-reusing lookup identity within one actual Pool, including across groups.
/// The two high bits of the slot word distinguish published and destroyed slots.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Publication(usize);

impl Publication {
    pub(super) const FIRST: Self = Self(1);

    fn check(&self, count: usize) -> Result<(), Error> {
        if count > PUBLISHED - self.0 {
            return Err(SourceError::IdentityExhausted.into());
        }
        Ok(())
    }

    fn take(&mut self) -> Result<Self, Error> {
        self.check(1)?;
        let issued = *self;
        self.0 += 1;
        Ok(issued)
    }
}

/// A completion number issued once by the original Pool.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Completion(usize);

impl Completion {
    pub(super) const FIRST: Self = Self(1);
    pub(super) const UNTRACKED: Self = Self(0);

    pub(super) fn take(&mut self) -> Self {
        if self.0 == DESTROYED {
            // Leave slot reuse available through recovery after the direct
            // completion numbers have been exhausted.
            return Self::UNTRACKED;
        }
        let issued = *self;
        self.0 += 1;
        issued
    }
}

/// The Pool Turn protects the free chain, lookup publication and reuse.
/// A unique stable owner can withdraw lookup, and a unique destroyer can
/// publish completion, with Release outside the Pool Turn.
pub(super) struct SlotState(AtomicUsize);

impl SlotState {
    // A free link is an index plus four, disjoint from either high-bit tag.
    pub(super) const MAX_SLOTS: usize = PUBLISHED - 4;

    pub(super) fn new(state: State) -> Self {
        Self(AtomicUsize::new(Self::encode(state)))
    }

    fn encode(state: State) -> usize {
        match state {
            State::Free(None) => 0,
            State::Reserved => 1,
            State::Occupied => 2,
            State::Published(publication) => PUBLISHED | publication.0,
            State::Reclaiming => 3,
            State::Destroyed(completion) => DESTROYED | completion.0,
            // Geometry bounds the index so adding four cannot enter either tag.
            State::Free(Some(next)) => next + 4,
        }
    }

    pub(super) fn get(&self) -> State {
        match self.0.load(Ordering::Acquire) {
            0 => State::Free(None),
            1 => State::Reserved,
            2 => State::Occupied,
            3 => State::Reclaiming,
            completed if completed & DESTROYED != 0 => {
                State::Destroyed(Completion(completed & !DESTROYED))
            }
            published if published & PUBLISHED != 0 => {
                State::Published(Publication(published & !PUBLISHED))
            }
            next => State::Free(Some(next - 4)),
        }
    }

    pub(super) fn set(&self, state: State) {
        self.0.store(Self::encode(state), Ordering::Relaxed);
    }

    fn withdraw_lookup(&self) {
        match self.get() {
            State::Published(_) => self
                .0
                .store(Self::encode(State::Occupied), Ordering::Release),
            State::Occupied => {}
            _ => unreachable!("original stable owner"),
        }
    }

    pub(super) fn complete_destruction(&self, completion: Completion) {
        self.0.store(
            Self::encode(State::Destroyed(completion)),
            Ordering::Release,
        );
    }
}

/// Neither a slot transition nor an object access borrows the group bytes
/// as an exclusive slice after publication.
pub(super) struct Slot<T> {
    pub(super) state: SlotState,
    pub(super) value: UnsafeCell<MaybeUninit<T>>,
}

/// A slot index within one exact generation of a Pool group.
#[derive(Clone, Copy)]
pub(super) struct SlotPosition {
    pub(super) group: GroupId,
    pub(super) index: usize,
}

pub(super) struct Claim<'pool, 'storage, T> {
    pub(super) pool: &'pool Pool<'storage, T>,
    position: SlotPosition,
    slot: NonNull<Slot<T>>,
}

// The owning token is unique, its borrow pins the Pool and mapping, and
// the value cannot have live borrows when that token moves. State remains
// under the Pool Turn. Moving the token moves the right to access and drop T.
unsafe impl<T: Send> Send for Claim<'_, '_, T> {}

impl<'pool, 'storage, T> Claim<'pool, 'storage, T> {
    pub(super) fn new(
        pool: &'pool Pool<'storage, T>,
        position: SlotPosition,
        slot: NonNull<Slot<T>>,
    ) -> Self {
        Self {
            pool,
            position,
            slot,
        }
    }

    // State transitions require the originating Turn or the unique right
    // to publish the destructor's completion.
    pub(super) fn state(&self) -> &SlotState {
        // The token holds the original Pool and the fixed, live slot.
        unsafe { &self.slot.as_ref().state }
    }

    pub(super) fn value(&self) -> *mut T {
        // The linear token gives exclusive value access. Inactive slots are
        // never exposed as &T and the state field is disjoint.
        unsafe { self.slot.as_ref().value.get().cast::<T>() }
    }

    pub(super) fn destroy(
        self,
        from: State,
    ) -> Result<DestructionReceipt<'pool, 'storage, T>, (Self, Error)> {
        let completion = match self.pool.state.acquire(|directory| {
            let slot = self.state();
            assert_eq!(slot.get(), from);
            slot.set(State::Reclaiming);
            directory.next_completion.take()
        }) {
            Ok(completion) => completion,
            Err(error) => return Err((self, error.into())),
        };
        let receipt = DestructionReceipt {
            pool: self.pool,
            position: self.position,
            completion,
        };
        // The unique claim excludes all borrows and a second destroyer.
        unsafe { self.value().drop_in_place() };
        // This is the final mapped-slot access. A recovery worker may release
        // the slot, and the group may shut, before the receipt is returned.
        self.state().complete_destruction(completion);
        Ok(receipt)
    }
}

/// Unique uninitialized slot in the original preparation.
#[must_use = "the original owner must initialize or release this slot"]
pub struct Reservation<'pool, 'storage, T>(pub(super) Claim<'pool, 'storage, T>);

/// The original preparation's valid object, still private.
#[must_use = "the original owner must publish or destroy its prepared object"]
pub struct Prepared<'pool, 'storage, T>(Claim<'pool, 'storage, T>);

/// The consumer's unique typed object. Borrowing does not leave this owner.
#[must_use = "the original owner must destroy and settle this object"]
pub struct Occupied<'pool, 'storage, T>(pub(super) Claim<'pool, 'storage, T>);

/// Direct receipt for one completed destructor. The Pool can also recover
/// the slot independently. This receipt keeps no pointer to the slot's bytes.
#[must_use = "release the slot directly or let the Pool recover it"]
pub struct DestructionReceipt<'pool, 'storage, T> {
    pool: &'pool Pool<'storage, T>,
    position: SlotPosition,
    completion: Completion,
}

impl<'pool, 'storage, T> Reservation<'pool, 'storage, T> {
    /// Write a supported value into the final slot. The Pool layout bounds
    /// this by-value transfer. Callers still budget constructing T itself.
    pub fn initialize(self, object: T) -> Prepared<'pool, 'storage, T> {
        // The reservation was removed from the free chain. Only it writes T.
        unsafe { self.0.value().write(object) };
        Prepared(self.0)
    }

    pub fn cancel(self) -> Result<(), (Self, Error)> {
        let result = self
            .0
            .pool
            .state
            .acquire(|directory| directory.release(self.0.position, State::Reserved));
        result
            .map_err(Error::from)
            .flatten()
            .map_err(|error| (self, error))
    }
}

impl<'pool, 'storage, T> Prepared<'pool, 'storage, T> {
    /// Transfer this object to its durable consumer position under the Turn.
    /// A rejected handoff returns the original prepared object.
    pub fn publish(
        self,
        receiver: &mut Option<Occupied<'pool, 'storage, T>>,
    ) -> Result<(), (Self, Error)> {
        if receiver.is_some() {
            return Err((self, Error::Receiver));
        }
        let pool = self.0.pool;
        let mut prepared = Some(self);
        match pool.state.acquire(|_| {
            prepared
                .take()
                .expect("single publication")
                .publish_to(receiver)
        }) {
            Ok(result) => result,
            Err(error) => Err((
                prepared.expect("preparation was not accepted"),
                Error::from(error),
            )),
        }
    }

    /// Publish directly into a protected consumer position, using its lock
    /// and the original Pool from this same held plan.
    pub fn publish_held<R>(
        self,
        held: &mut TurnAccess<'_>,
        receiver: &TurnLock<R>,
        select: impl FnOnce(&mut R) -> &mut Option<Occupied<'pool, 'storage, T>>,
    ) -> Result<(), (Self, Error)> {
        let Some((_state, receiver)) = held.access_pair(&self.0.pool.state, receiver) else {
            return Err((self, SourceError::Protection.into()));
        };
        self.publish_to(select(receiver))
    }

    fn publish_to(
        self,
        receiver: &mut Option<Occupied<'pool, 'storage, T>>,
    ) -> Result<(), (Self, Error)> {
        if receiver.is_some() {
            return Err((self, Error::Receiver));
        }
        *receiver = Some(self.occupy());
        Ok(())
    }

    fn occupy(self) -> Occupied<'pool, 'storage, T> {
        let claim = self.0;
        let state = claim.state();
        assert_eq!(state.get(), State::Reserved);
        state.set(State::Occupied);
        Occupied(claim)
    }

    pub fn destroy(self) -> Result<Reservation<'pool, 'storage, T>, (Self, Error)> {
        // Check the ordinary execution context before running a destructor.
        // The original preparation retains exclusive ownership throughout.
        if let Err(error) = self.0.pool.state.acquire(|_| {
            assert_eq!(self.0.state().get(), State::Reserved);
        }) {
            return Err((self, error.into()));
        }
        unsafe { self.0.value().drop_in_place() };
        Ok(Reservation(self.0))
    }
}

impl<'storage, T> Pool<'storage, T> {
    /// Acquire a value for a caller's already protected linear collection.
    /// The caller must install the returned token before leaving this Turn.
    pub(crate) fn occupy_value_held<'pool>(
        &'pool self,
        held: &mut TurnAccess<'_>,
        value: T,
    ) -> Result<Occupied<'pool, 'storage, T>, (T, Error)> {
        let Some(directory) = held.access(&self.state) else {
            return Err((value, SourceError::Protection.into()));
        };
        let mut reservation = None;
        if let Err(error) = self.reserve_to(directory, &mut reservation) {
            return Err((value, error));
        }
        Ok(reservation
            .expect("original reservation")
            .initialize(value)
            .occupy())
    }

    /// Initialize and publish a value in one joint Turn. No preparation escapes
    /// this operation; the final occupied owner is installed before returning.
    /// Missing protection, an occupied receiver, or exhausted supply returns
    /// the original value without changing either owner's state.
    pub fn occupy_held<'pool, R>(
        &'pool self,
        held: &mut TurnAccess<'_>,
        receiver: &TurnLock<R>,
        select: impl FnOnce(&mut R) -> &mut Option<Occupied<'pool, 'storage, T>>,
        value: T,
    ) -> Result<(), (T, Error)> {
        let Some((directory, receiver)) = held.access_pair(&self.state, receiver) else {
            return Err((value, SourceError::Protection.into()));
        };
        let position = select(receiver);
        if position.is_some() {
            return Err((value, Error::Receiver));
        }
        let mut reservation = None;
        if let Err(error) = self.reserve_to(directory, &mut reservation) {
            return Err((value, error));
        }
        let prepared = reservation.expect("original reservation").initialize(value);
        *position = Some(prepared.occupy());
        Ok(())
    }
}

impl<'pool, 'storage, T> Occupied<'pool, 'storage, T> {
    pub fn get(&self) -> &T {
        // A published slot is initialized. Its owner cannot be consumed while
        // this borrow lasts.
        unsafe { &*self.0.value() }
    }

    pub(crate) fn get_mut(&mut self) -> &mut T {
        // The unique occupied owner holds the initialized value. Issuing
        // shared stable references requires consuming this owner.
        unsafe { &mut *self.0.value() }
    }

    pub(crate) fn pool(&self) -> &'pool Pool<'storage, T> {
        self.0.pool
    }

    /// Move the unique ordinary value out and return its slot in the same
    /// Pool Turn. No destructor runs here. The receiving owner must retain
    /// any outstanding domain responsibilities in the returned value.
    pub(crate) fn take_held(self, held: &mut TurnAccess<'_>) -> Result<T, (Self, Error)> {
        let Some(directory) = held.access(&self.0.pool.state) else {
            return Err((self, SourceError::Protection.into()));
        };
        if let Err(error) = directory.release(self.0.position, State::Occupied) {
            return Err((self, error));
        }
        // The same Pool Turn excludes reuse or group retirement until the
        // uniquely owned initialized value has moved out of the original slot.
        Ok(unsafe { self.0.value().read() })
    }

    /// Return a value that has no Rust destructor in the original Pool Turn.
    /// The consumer must already have discharged every domain obligation.
    pub(crate) fn release_trivial_held(
        self,
        held: &mut TurnAccess<'_>,
    ) -> Result<(), (Self, Error)> {
        const { assert!(!core::mem::needs_drop::<T>()) };
        let Some(directory) = held.access(&self.0.pool.state) else {
            return Err((self, SourceError::Protection.into()));
        };
        directory
            .release(self.0.position, State::Occupied)
            .map_err(|error| (self, error))
    }

    pub fn destroy(self) -> Result<DestructionReceipt<'pool, 'storage, T>, (Self, Error)> {
        self.0
            .destroy(State::Occupied)
            .map_err(|(claim, error)| (Self(claim), error))
    }
}

impl<T> DestructionReceipt<'_, '_, T> {
    /// Settle the original slot directly under the Pool Turn. If recovery
    /// already settled it, return Stale without touching any later lifetime.
    /// Exhausting the Pool's non-reusing numbers leaves scan recovery available.
    pub fn release(self) -> Result<(), (Self, Error)> {
        if self.completion == Completion::UNTRACKED {
            return Err((self, SourceError::IdentityExhausted.into()));
        }
        let result = self.pool.state.acquire(|directory| {
            directory.release(self.position, State::Destroyed(self.completion))
        });
        result
            .map_err(Error::from)
            .flatten()
            .map_err(|error| (self, error))
    }
}

/// One pass over the resident groups. This cursor retains no group,
/// publication or obligation. Start a new pass when changing the search.
#[derive(Default)]
pub struct SlotCursor {
    group: usize,
    slot: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReleaseProgress {
    Released,
    More,
    End,
}

impl SlotCursor {
    // A group advance and a slot inspection each consume one step. Inspect
    // only while the caller holds this directory. The result cannot borrow
    // a slot which may be reclaimed after leaving that Turn.
    fn find<T, R>(
        &mut self,
        directory: &Directory<'_, T>,
        budget: usize,
        mut inspect: impl FnMut(usize, usize, &Slot<T>) -> Option<R>,
    ) -> Discovery<R> {
        const SCAN_LIMIT: usize = 64;
        for _ in 0..budget.min(SCAN_LIMIT) {
            if self.group >= directory.extent {
                *self = Self::default();
                return Discovery::End;
            }
            let group = self.group;
            if let Some(GroupRecord::Open(record)) = &directory.groups[group].record
                && self.slot < record.geometry.slots
            {
                let index = self.slot;
                self.slot += 1;
                // The directory keeps the checked group mapped.
                let slot = unsafe { record.slot(index).as_ref() };
                if let Some(found) = inspect(group, index, slot) {
                    return Discovery::Found(found);
                }
            } else {
                self.group += 1;
                self.slot = 0;
            }
        }
        Discovery::More
    }
}

impl<T> Pool<'_, T> {
    /// Settle at most one destroyed slot. Inspect at most `budget` directory
    /// steps or slots (capped at 64). End resets the cursor for another pass.
    /// A failed acquisition leaves the cursor intact.
    pub fn release_destroyed(
        &self,
        cursor: &mut SlotCursor,
        budget: usize,
    ) -> Result<ReleaseProgress, Error> {
        Ok(self.state.acquire(|state| {
            match cursor.find(state, budget, |group, index, slot| {
                // Acquire observes the destructor's normal completion.
                if let State::Destroyed(completion) = slot.state.get() {
                    Some((group, index, completion))
                } else {
                    None
                }
            }) {
                Discovery::Found((group, index, completion)) => {
                    let position = SlotPosition {
                        group: state.groups[group].id(group).expect("open group"),
                        index,
                    };
                    state
                        .release(position, State::Destroyed(completion))
                        .expect("completion observed under the same Turn");
                    ReleaseProgress::Released
                }
                Discovery::More => ReleaseProgress::More,
                Discovery::End => ReleaseProgress::End,
            }
        })?)
    }
}
