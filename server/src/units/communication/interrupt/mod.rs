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
        identity::treaty::Generation,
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
pub struct BindingId(UseTarget);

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

struct Binding {
    uses: [RegisteredUse; 2],
    hardware: Hardware,
}

impl Binding {
    fn id(&self) -> BindingId {
        BindingId(self.uses[0].locator().target())
    }

    fn keys(&self) -> [Registration; 2] {
        self.uses.each_ref().map(RegisteredUse::locator)
    }
}

#[derive(Clone, Copy)]
struct Sender<const N: usize> {
    tick: &'static Tick<N>,
    holding: HoldingAccess<SignPermit>,
}

#[derive(Clone, Copy)]
enum Link<const N: usize> {
    Bound(Sender<N>),
    Shutting,
}

impl<const N: usize> Link<N> {
    fn sender(self) -> Result<Sender<N>, Error> {
        match self {
            Self::Bound(sender) => Ok(sender),
            Self::Shutting => Err(Error::Shutting),
        }
    }
}

enum State<const N: usize> {
    Vacant(Option<Generation>),
    Registered(Binding, Link<N>),
}

impl<const N: usize> State<N> {
    fn original(&mut self, id: BindingId) -> Result<&mut Binding, Error> {
        match self {
            Self::Registered(b, _) if b.id() == id => Ok(b),
            _ => Err(Error::Stale),
        }
    }

    fn phase(&self, id: BindingId) -> Result<Phase, Error> {
        Ok(match self.lookup(id)?.1 {
            Link::Bound(_) => Phase::Bound,
            Link::Shutting => Phase::Shutting,
        })
    }

    fn lookup(&self, id: BindingId) -> Result<(&Binding, Link<N>), Error> {
        match self {
            Self::Registered(binding, link) if binding.id() == id => Ok((binding, *link)),
            _ => Err(Error::Stale),
        }
    }
}

impl<const N: usize> InterruptSource<N> {
    pub const fn new(controller: PhysicalAddress, number: u32, control: Published<Target>) -> Self {
        Self {
            controller,
            number,
            control,
            sender: HoldingSlot::new(),
            state: TurnLock::new(State::Vacant(None)),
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

    // Binding IDs validated by this source name the original registered uses.
    // Their target also supplies the generation for the next vacant position.
    fn generation(&self, id: BindingId) -> Generation {
        let (slot, generation) =
            id.0.identity::<Self>(ptr::from_ref(self).addr(), Generation::FIRST)
                .expect("original IRQ target");
        assert_eq!(slot.index(), self.number as usize);
        generation
    }

    /// Phase is an observation only. A branch can close before its sweep.
    pub fn inspect(&self, id: BindingId) -> Result<Phase, Error> {
        self.state.acquire(|state| state.phase(id))?
    }
}

#[cfg(test)]
#[path = "../../../../tests/units/communication/interrupt.rs"]
mod tests;
