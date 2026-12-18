//! A Cage owns one generation of handles, receives, bindings and objects.
//! Closing seals distribution and leaves the original receipts addressable.
//! Each advance visits both object retirement and the local tables so that
//! a pending dependency cannot starve the release that will settle it.

use core::{
    ptr,
    sync::atomic::{AtomicUsize, Ordering},
};

use crate::utils::{
    allocator::treaty::pool,
    identity::treaty::{Generation, LocalPosition, Location, Outcome},
    sync::treaty::{TurnAccess, TurnAcquireError, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};

use super::pend;
pub(crate) use binding::Binding;
pub(crate) use binding::BindingRef;
pub use construction::CageTarget;
pub(crate) use construction::PreparedCage;
use handle::HandleRelease;
pub use handle::LocalHandle;
pub use permit::CageBind;
pub(super) use permit::DeriveSeal;
pub use receive::PayloadResult;
use receive::ReceiveState;
pub use receive::consent;
pub use receive::{BytesResult, CopyDelivery, CopyReceive};
pub use receive::{CageReceipts, Cancel, GrantModes, InitialHandles, InitialReceive, LocalReceive};
pub(crate) use receive::{Delivery, INITIAL_LIMIT, InitialDelivery};
pub(super) use receive::{PayloadReceiveSeal, ReceiveSeal};
use supply::Positions;
pub use supply::Segment;

mod binding;
mod construction;
mod handle;
mod lifecycle;
mod object;
pub use super::pend::RootIndex as ObjectRoots;
pub(crate) use object::ObjectKey;
pub use object::{Directory, ObjectProgress, ObjectSlot, PrivateCage, Published, ReturnedObject};
pub(super) use object::{DirectoryAppointment, IssueSeal, Issuer, PublicationSeal};
mod permit;
mod receive;
mod supply;
mod wire;

#[cfg(test)]
#[path = "../../../tests/basis/cage/receive.rs"]
mod tests;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Gone,
    Shutting,
    NotShutting,
    StaleHandle,
    StaleReceive,
    StaleBinding,
    WrongAudience,
    TypeMismatch,
    Cancelled,
    Delivered,
    Pending,
    Installed,
    Capacity,
    IdentityExhausted,
    References,
    Protection,
    Acquire(TurnAcquireError),
    Pend(pend::Error),
    Pool(pool::Error),
}

impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}

impl From<pend::Error> for Error {
    fn from(error: pend::Error) -> Self {
        Self::Pend(error)
    }
}

const HANDLES: usize = 4;
const RECEIVES: usize = 4;
const BINDINGS: usize = 16;
const BORROWS: usize = 16;
const SUPPLIED_HANDLES: usize = 2;
const SUPPLIED_RECEIVES: usize = 2;
const SUPPLIED_BINDINGS: usize = 4;

// The close position includes the boundary immediately after the last
// handle. Check the combined resident and extension capacities at build time.
const _: () =
    assert!(RECEIVES + SUPPLIED_RECEIVES + HANDLES + SUPPLIED_HANDLES <= u8::MAX as usize);

struct State {
    wire_last: u64,
    // A private generation admits construction only. Once public,
    // closure retains the same generation and the exact close cursor.
    publication: LocalPosition<Outcome<(), (), u8>>,
    positions: Positions,
    objects: object::Objects,
}

impl State {
    const EMPTY: Self = Self {
        wire_last: 0,
        publication: LocalPosition {
            generation: None,
            audience: (),
            state: Outcome::Vacant,
        },
        positions: Positions::EMPTY,
        objects: object::Objects::EMPTY,
    };
}

/// Caller-owned resident storage. Only the trusted constructor can create a
/// fresh generation; all four receive and handle slots are prepaid here.
pub struct CageStorage {
    distribution: pend::DistributionGate,
    borrows: AtomicUsize,
    state: TurnLock<State>,
}

impl CageStorage {
    /// Available to a fresh generation before any Handles are installed.
    pub const fn handle_capacity(extended: bool) -> usize {
        HANDLES + if extended { SUPPLIED_HANDLES } else { 0 }
    }

    pub const fn new() -> Self {
        Self {
            distribution: pend::DistributionGate::new(),
            borrows: AtomicUsize::new(0),
            state: TurnLock::new(State::EMPTY),
        }
    }

    pub fn create(&'static self) -> Result<CageOwner, Error> {
        self.prepare_private().map(PrivateCage::into_owner)
    }

    pub fn prepare_private(&'static self) -> Result<PrivateCage, Error> {
        self.state
            .acquire(|state| self.initialize_open(state).map(CageOwner).map(PrivateCage))?
    }

    fn initialize(&'static self, state: &mut State) -> Result<CageLocator, Error> {
        let generation = state.prepare()?;
        state.positions = Positions::EMPTY;
        state.objects = object::Objects::EMPTY;
        Ok(CageLocator::at(self, generation))
    }

    fn initialize_open(&'static self, state: &mut State) -> Result<CageLocator, Error> {
        let reference = self.initialize(state)?;
        self.open_prepared(state, reference.position.generation);
        Ok(reference)
    }

    fn open_prepared(&self, state: &mut State, generation: Generation) {
        state.publish(generation);
        self.distribution.open(generation);
    }
}

impl Default for CageStorage {
    fn default() -> Self {
        Self::new()
    }
}

/// Only the original locator has access to the Cage operations. An
/// identity can be compared and stored without retaining a live binding.
pub type CageId = CageLocator<pend::Observe>;

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct CageLocator<Role = ()> {
    position: Location<CageStorage>,
    role: core::marker::PhantomData<fn() -> Role>,
}

impl core::fmt::Debug for CageId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("CageId")
            .field("storage", &ptr::from_ref(self.position.storage).addr())
            .field("generation", &self.position.generation)
            .finish()
    }
}

impl<Role> CageLocator<Role> {
    fn at(storage: &'static CageStorage, generation: Generation) -> Self {
        Self::original(Location {
            storage,
            generation,
        })
    }

    fn original(position: Location<CageStorage>) -> Self {
        Self {
            position,
            role: core::marker::PhantomData,
        }
    }
}

impl CageId {
    fn locator(self) -> CageLocator {
        CageLocator::original(self.position)
    }
}

impl CageLocator {
    pub fn id(self) -> CageId {
        CageId::original(self.position)
    }

    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        plan.include(&self.position.storage.state);
    }

    fn check(self, state: &State) -> Result<(), Error> {
        if state.live() != Some(self.position.generation) {
            return Err(Error::Gone);
        }
        Ok(())
    }

    fn locked<'a>(self, held: &'a mut TurnAccess<'_>) -> Result<&'a mut State, Error> {
        let state = held
            .access(&self.position.storage.state)
            .ok_or(Error::Protection)?;
        self.check(state)?;
        Ok(state)
    }

    /// Retain the table for a scoped access. The scope must obey the
    /// trusted execution contract for guards and external borrows.
    pub fn with_borrow<R>(self, access: impl FnOnce() -> R) -> Result<R, Error> {
        let count = &self.position.storage.borrows;
        let _borrow = self.position.storage.state.acquire(|state| {
            self.check(state)?;
            state.check_open()?;
            CageBorrow::acquire(count)
        })??;
        Ok(access())
    }

    pub fn counts(self) -> Result<(usize, usize), Error> {
        self.position.storage.state.acquire(|state| {
            self.check(state)?;
            Ok((
                state.positions.bindings(),
                self.position.storage.borrows.load(Ordering::Acquire),
            ))
        })?
    }
}

struct CageBorrow(&'static AtomicUsize);

impl CageBorrow {
    /// The Cage Turn serializes new borrows and closure. Returns can race.
    fn acquire(count: &'static AtomicUsize) -> Result<Self, Error> {
        if count.load(Ordering::Relaxed) == BORROWS {
            return Err(Error::References);
        }
        count.fetch_add(1, Ordering::Relaxed);
        Ok(Self(count))
    }
}

impl Drop for CageBorrow {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

pub struct CageOwner(CageLocator);

impl CageOwner {
    pub fn reference(&self) -> CageLocator {
        self.0
    }

    pub fn receipts(&self) -> CageReceipts {
        CageReceipts(self.0)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CloseProgress {
    Pending,
    AwaitUse(crate::basis::pend::Sweep),
    Retired,
}

impl State {
    fn receive_capacity(&self) -> usize {
        RECEIVES + SUPPLIED_RECEIVES * usize::from(self.positions.supplied.is_some())
    }
}

impl CageStorage {
    /// Recover accepted closure from the original preallocated position.
    pub fn resume_close(&'static self) -> Result<Option<CageClose>, Error> {
        Ok(self.state.acquire(|state| {
            state
                .closing()
                .map(|generation| CageClose(CageLocator::at(self, generation)))
        })?)
    }
}

impl CageOwner {
    pub fn begin_close(&self) -> Result<(), Error> {
        let home = self.reference();
        home.position.storage.state.acquire(|state| {
            home.check(state)?;
            home.position.storage.distribution.shut();
            state.shut();
            Ok(())
        })?
    }

    pub fn advance_close(&self, mode: TurnMode) -> Result<CloseProgress, Error> {
        CageClose(self.0).advance_close(mode)
    }
}

/// Access to an accepted close in its original Cage generation.
pub struct CageClose(CageLocator);

impl CageClose {
    /// Work discovered under the Cage Turn can require an independent pool
    /// or Pend Turn. Only advance the cursor after that release commits.
    pub fn advance_close(&self, mode: TurnMode) -> Result<CloseProgress, Error> {
        let reference = self.0;
        let sweep = reference.advance_object(mode)?;
        let step = reference.position.storage.state.acquire(|state| {
            reference.check(state)?;
            state.close_step(reference)
        })??;
        let progress = match step {
            CloseStep::Pending => CloseProgress::Pending,
            CloseStep::Retired => CloseProgress::Retired,
            CloseStep::ReturnSegment(pool) => reference.return_segment(pool, mode)?,
            CloseStep::Release(release) => self.release_handle(release, mode)?,
        };
        match (sweep, progress) {
            (Some(original), CloseProgress::Pending) => Ok(CloseProgress::AwaitUse(original)),
            (_, progress) => Ok(progress),
        }
    }

    fn release_handle(
        &self,
        release: HandleRelease,
        mode: TurnMode,
    ) -> Result<CloseProgress, Error> {
        let reference = self.0;
        let mut work = TurnWorkspace::<3>::new();
        let mut pins = [const { None }; 1];
        let mut plan = work.plan_with_pins(&mut pins);
        release.plan(&mut plan)?;
        let handle = release.handle;
        plan.acquire(mode, |held| {
            let state = reference.locked(held)?;
            if state.cursor()? != state.receive_capacity() + handle.0.slot().index()
                || state.handle(handle.0.local())?.is_vacant()
            {
                return Ok(CloseProgress::Pending);
            }
            release.settle(held, None)?;
            reference.locked(held)?.advance();
            Ok(CloseProgress::Pending)
        })?
    }
}

enum CloseStep {
    Pending,
    Release(HandleRelease),
    ReturnSegment(&'static pool::Pool<'static, Segment>),
    Retired,
}

impl State {
    fn close_step(&mut self, reference: CageLocator) -> Result<CloseStep, Error> {
        let cursor = self.cursor()?;
        let receives = self.receive_capacity();
        if cursor < receives {
            self.close_receive(cursor);
            self.advance();
            return Ok(CloseStep::Pending);
        }
        if self.retire_abandoned_receive()
            || self.positions.bindings() != 0
            || reference.position.storage.borrows.load(Ordering::Acquire) != 0
        {
            return Ok(CloseStep::Pending);
        }

        let slot = cursor - receives;
        let position = self.handle_positions().nth(slot);
        if let Some(position) = position {
            if let Some(release) = HandleRelease::at(reference, slot, position) {
                return Ok(CloseStep::Release(release));
            }
            self.advance();
            return Ok(CloseStep::Pending);
        }

        if self
            .receive_positions()
            .any(|entry| !matches!(entry.state, ReceiveState::Vacant))
            || !self.objects.is_empty()
        {
            return Ok(CloseStep::Pending);
        }
        if let Some(segment) = self.positions.supplied.as_ref() {
            return Ok(CloseStep::ReturnSegment(segment.pool()));
        }
        self.retire();
        Ok(CloseStep::Retired)
    }
}
