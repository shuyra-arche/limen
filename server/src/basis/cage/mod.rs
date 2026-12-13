//! Independently live internal handle namespaces and their preallocated receivers.

use core::{
    ptr,
    sync::atomic::{AtomicUsize, Ordering},
};

use crate::utils::{
    allocator::treaty::pool,
    identity::treaty::Generation,
    sync::treaty::{TurnAccess, TurnAcquireError, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};

use super::pend;
pub(crate) use binding::Binding;
pub(crate) use binding::BindingRef;
pub use construction::CageTarget;
pub(crate) use construction::PreparedCage;
pub use handle::LocalHandle;
use lifecycle::Lifecycle;
pub use permit::CageBind;
pub(super) use permit::DeriveSeal;
pub use receive::PayloadResult;
use receive::ReceiveState;
pub use receive::consent;
pub use receive::{BytesResult, CopyDelivery, CopyReceive};
pub use receive::{CageReceipts, Cancel, InitialHandles, InitialReceive, LocalReceive};
pub(crate) use receive::{Delivery, INITIAL_LIMIT, InitialDelivery};
pub(super) use receive::{PayloadReceiveSeal, ReceiveSeal};
pub use retirement::{CageClose, CloseProgress};
use supply::Positions;
pub use supply::Segment;

mod binding;
mod construction;
mod handle;
mod lifecycle;
mod object;
pub use super::pend::RootIndex as ObjectRoots;
pub use object::{Directory, ObjectProgress, ObjectSlot, PrivateCage, Published, ReturnedObject};
pub(super) use object::{DirectoryAppointment, IssueSeal, PublicationSeal};
mod permit;
mod receive;
mod retirement;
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

struct State {
    wire_last: u64,
    lifecycle: Lifecycle,
    positions: Positions,
    objects: object::Objects,
}

impl State {
    const EMPTY: Self = Self {
        wire_last: 0,
        lifecycle: Lifecycle::Vacant(None),
        positions: Positions::EMPTY,
        objects: object::Objects::EMPTY,
    };

    fn check_open(&self) -> Result<(), Error> {
        self.lifecycle.check_open()
    }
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
        let generation = state.lifecycle.prepare()?;
        *state = State {
            lifecycle: state.lifecycle,
            wire_last: state.wire_last,
            ..State::EMPTY
        };
        Ok(CageLocator {
            storage: self,
            generation,
        })
    }

    fn initialize_open(&'static self, state: &mut State) -> Result<CageLocator, Error> {
        let reference = self.initialize(state)?;
        self.open_prepared(state, reference.generation);
        Ok(reference)
    }

    fn open_prepared(&self, state: &mut State, generation: Generation) {
        state.lifecycle.publish(generation);
        self.distribution.open(generation);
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
pub struct CageLocator {
    storage: &'static CageStorage,
    generation: Generation,
}

impl PartialEq for CageLocator {
    fn eq(&self, other: &Self) -> bool {
        ptr::eq(self.storage, other.storage) && self.generation == other.generation
    }
}
impl Eq for CageLocator {}

impl CageLocator {
    pub fn id(self) -> CageId {
        CageId {
            storage: ptr::from_ref(self.storage).addr(),
            generation: self.generation,
        }
    }

    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        plan.include(&self.storage.state);
    }

    fn check(self, state: &State) -> Result<(), Error> {
        if state.lifecycle.live() != Some(self.generation) {
            return Err(Error::Gone);
        }
        Ok(())
    }

    fn locked<'a>(self, held: &'a mut TurnAccess<'_>) -> Result<&'a mut State, Error> {
        let state = held.access(&self.storage.state).ok_or(Error::Protection)?;
        self.check(state)?;
        Ok(state)
    }

    /// Retain the table for a scoped access. The scope must obey the
    /// trusted execution contract for guards and external borrows.
    pub fn with_borrow<R>(self, access: impl FnOnce() -> R) -> Result<R, Error> {
        let count = &self.storage.borrows;
        let _borrow = self.storage.state.acquire(|state| {
            self.check(state)?;
            state.check_open()?;
            CageBorrow::acquire(count)
        })??;
        Ok(access())
    }

    pub fn counts(self) -> Result<(usize, usize), Error> {
        self.storage.state.acquire(|state| {
            self.check(state)?;
            Ok((
                state.positions.bindings,
                self.storage.borrows.load(Ordering::Acquire),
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
