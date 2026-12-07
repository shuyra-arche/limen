//! Independently live internal handle namespaces and their preallocated receivers.

use core::{
    ptr,
    sync::atomic::{AtomicUsize, Ordering},
};

use crate::metal::{
    identity::treaty::Generation,
    memory::allocator::treaty::pool::{self, Occupied},
    sync::treaty::{TurnAccess, TurnAcquireError, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};

use super::pend::{self, HoldingPosition};
use binding::BindingPosition;
pub(crate) use binding::CageBinding;
pub(crate) use binding::CageBindingRef;
pub use construction::CageTarget;
pub(crate) use construction::PreparedCage;
pub use handle::LocalHandle;
pub use permit::CageBind;
pub(super) use permit::DeriveSeal;
pub(crate) use receive::CopyDelivery;
pub use receive::CopyReceive;
pub use receive::PayloadResult;
pub use receive::consent;
use receive::{Audience, ReceivePosition, ReceiveState};
pub use receive::{CageReceipts, Cancel, InitialHandles, InitialReceive, LocalReceive};
pub(crate) use receive::{Delivery, INITIAL_LIMIT, InitialDelivery};
pub(super) use receive::{PayloadReceiveSeal, ReceiveSeal};
pub use retirement::{CageClose, CloseProgress};
pub use supply::Segment;

mod binding;
mod construction;
mod handle;
mod object;
pub use super::pend::RootIndex as ObjectRoots;
pub use object::{Directory, ObjectProgress, ObjectSlot, PrivateCage, Published, ReturnedObject};
pub(super) use object::{DirectoryAppointment, IssueSeal, PublicationSeal};
mod permit;
mod receive;
mod retirement;
mod supply;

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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    Vacant,
    Preparing,
    Open,
    Shutting,
}

struct Tables<const H: usize, const R: usize, const B: usize> {
    binding_slots: [BindingPosition; B],
    handles: [HoldingPosition; H],
    receives: [ReceivePosition; R],
}

impl<const H: usize, const R: usize, const B: usize> Tables<H, R, B> {
    const EMPTY: Self = Self {
        binding_slots: [const { BindingPosition::Vacant(None) }; B],
        handles: [const { HoldingPosition::EMPTY }; H],
        receives: [const {
            ReceivePosition {
                generation: None,
                audience: Audience::Owner,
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
    closing_at: usize,
    objects: [Option<object::Entry>; object::OBJECTS],
    next_object: usize,
}

impl State {
    const EMPTY: Self = Self {
        generation: None,
        phase: Phase::Vacant,
        bindings: 0,
        resident: Tables::EMPTY,
        supplied: None,
        closing_at: 0,
        objects: [None; object::OBJECTS],
        next_object: 0,
    };

    fn check_open(&self) -> Result<(), Error> {
        match self.phase {
            Phase::Open => Ok(()),
            Phase::Shutting => Err(Error::Shutting),
            Phase::Vacant => Err(Error::Gone),
            Phase::Preparing => Err(Error::Gone),
        }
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
        self.state.acquire(|state| {
            self.initialize(state, Phase::Open)
                .map(CageOwner)
                .map(PrivateCage)
        })?
    }

    fn initialize(&'static self, state: &mut State, phase: Phase) -> Result<CageLocator, Error> {
        if state.phase != Phase::Vacant {
            return Err(Error::Installed);
        }
        let generation = Generation::next(state.generation).ok_or(Error::IdentityExhausted)?;
        *state = State::EMPTY;
        state.generation = Some(generation);
        state.phase = phase;
        if phase == Phase::Open {
            self.distribution.open(generation);
        }
        Ok(CageLocator {
            storage: self,
            generation,
        })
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
        let _ = plan.insert(&self.storage.state);
    }

    fn check(self, state: &State) -> Result<(), Error> {
        if state.generation != Some(self.generation)
            || !matches!(state.phase, Phase::Open | Phase::Shutting)
        {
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
            Ok((state.bindings, self.storage.borrows.load(Ordering::Acquire)))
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
