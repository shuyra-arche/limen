//! One controller-owned IRQ and its software notification relationship.
//! Hardware reception and programming remain with the controller.

mod binding;
mod provider;
pub use provider::InterruptProvider;
mod delivery;
mod programming;
mod retirement;
pub use delivery::Batch;
use programming::Hardware;
pub use programming::{ProgrammingId, Progress};

use core::ptr;
use metal::model::PhysicalAddress;

use crate::{
    basis::{
        cage::Published,
        pend::{
            HoldingAccess, HoldingSlot, RegisteredUse, Registration, UseTarget,
            role::{Class, Target},
        },
        sign::{GrantError, SignPermit, Tick},
    },
    cross::holding::SourceError,
    utils::{
        identity::treaty::{Generation, LocalPosition},
        sync::treaty::{TurnAcquireError, TurnLock},
    },
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquire(TurnAcquireError),
    Source(SourceError),
    Grant(GrantError),
    WrongSource,
    Pending,
    Occupied,
    Exhausted,
    Stale,
    Shutting,
}

impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}

impl From<SourceError> for Error {
    fn from(error: SourceError) -> Self {
        Self::Source(error)
    }
}

impl From<GrantError> for Error {
    fn from(error: GrantError) -> Self {
        Self::Grant(error)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BindingId {
    source: usize,
    generation: Generation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    Bound,
    Shutting,
}

/// The controller supplies one stable owner per IRQ. Only this owner can
/// consume the original role publication. A number never selects a grant.
pub struct InterruptSource<const N: usize> {
    controller: PhysicalAddress,
    number: u32,
    control: Published<Target>,
    sender: HoldingSlot<SignPermit>,
    state: TurnLock<State<N>>,
    history: TurnLock<Option<programming::History>>,
}

struct Binding<const N: usize> {
    // Closing returns the private holding. The registrations and any
    // unsettled hardware survive until retirement of this generation.
    sender: Option<Sender<N>>,
    uses: [RegisteredUse; 2],
    hardware: Hardware,
}

impl<const N: usize> Binding<N> {
    fn keys(&self) -> [Registration; 2] {
        self.uses.each_ref().map(RegisteredUse::locator)
    }
}

#[derive(Clone, Copy)]
struct Sender<const N: usize> {
    tick: &'static Tick<N>,
    holding: HoldingAccess<SignPermit>,
}

type State<const N: usize> = LocalPosition<Option<Binding<N>>>;

impl<const N: usize> InterruptSource<N> {
    // Only the permanent source issues these keys. Its controller, IRQ
    // number and Tick capacity cannot change while the position exists.
    fn identity(&self, generation: Generation) -> BindingId {
        BindingId {
            source: ptr::from_ref(self).addr(),
            generation,
        }
    }

    fn original<'a>(
        &self,
        state: &'a mut State<N>,
        id: BindingId,
    ) -> Result<&'a mut Binding<N>, Error> {
        if !self.state.holds_value_at(ptr::from_ref(state).addr())
            || state.generation.map(|g| self.identity(g)) != Some(id)
        {
            return Err(Error::Stale);
        }
        state.state.as_mut().ok_or(Error::Stale)
    }

    fn phase(&self, state: &mut State<N>, id: BindingId) -> Result<Phase, Error> {
        Ok(if self.original(state, id)?.sender.is_some() {
            Phase::Bound
        } else {
            Phase::Shutting
        })
    }

    pub const fn new(controller: PhysicalAddress, number: u32, control: Published<Target>) -> Self {
        Self {
            controller,
            number,
            control,
            sender: HoldingSlot::new(),
            state: TurnLock::new(LocalPosition {
                generation: None,
                audience: (),
                state: None,
            }),
            history: TurnLock::new(None),
        }
    }

    pub fn source(&self) -> (PhysicalAddress, u32) {
        (self.controller, self.number)
    }

    pub fn class() -> Class {
        Class::new(0x0501, 1).expect("InterruptSource role")
    }

    pub fn control(&self) -> &Published<Target> {
        &self.control
    }

    fn target(&'static self, generation: Generation) -> UseTarget {
        // A static record cannot move or be recycled for another controller.
        UseTarget::new::<Self>(
            ptr::from_ref(self).addr(),
            Generation::FIRST,
            self.number as usize,
            generation,
        )
    }

    /// Phase is an observation only. A branch can close before its sweep.
    pub fn inspect(&self, id: BindingId) -> Result<Phase, Error> {
        self.state.acquire(|state| self.phase(state, id))?
    }
}

#[cfg(test)]
#[path = "../../../../tests/units/communication/interrupt.rs"]
mod tests;
