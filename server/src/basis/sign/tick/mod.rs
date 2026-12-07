//! Resident Tick notifications and their source registrations.

use core::{num::NonZeroU64, ptr};

mod grant;
pub(in crate::basis) use grant::{DeriveSeal, FoundingSeal};

pub use grant::{
    GrantError, SignPermit, SignRights, TickGrants, TickOwner, TickPublication, TickSupply,
};

use super::{
    Member, WaitError, WaitOutcome,
    registration::{LocalTable, RegistrationId, Registrations, SourceId},
};
use crate::{
    basis::pend::{HoldingAccess, Registration},
    metal::sync::treaty::{TurnAccess, TurnAcquireError, TurnLock, TurnPlan},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TickError {
    Acquire(TurnAcquireError),
    Shutting,
    Capacity,
    IdentityExhausted,
    Denied,
    Gone,
    State,
}

impl From<TurnAcquireError> for TickError {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}

/// One exact incarnation of a resident Tick. A locator grants no operation rights.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TickId {
    owner: usize,
    generation: NonZeroU64,
}

impl TickId {
    pub(crate) fn source_id(self) -> SourceId {
        SourceId {
            address: self.owner,
            generation: self.generation,
        }
    }

    pub(crate) fn generation(self) -> NonZeroU64 {
        self.generation
    }
}

/// A coalescing notification. `new` supplies a trusted Kernel source.
/// `with_grants` supplies reusable storage for Pend-authorized Ticks.
/// A direct wait borrows a resident Tick. Its local registrations remain live until the waiting Tock settles.
pub struct Tick<const CAPACITY: usize> {
    state: TurnLock<State<CAPACITY>>,
}

impl<const CAPACITY: usize> Tick<CAPACITY> {
    pub const fn new() -> Self {
        Self {
            state: TurnLock::new(State::new()),
        }
    }

    pub(crate) fn plan<'a>(&'a self, plan: &mut TurnPlan<'a, '_>) {
        plan.insert(&self.state).expect("Tick owner");
    }

    pub(crate) fn check_trusted_held(&self, held: &mut TurnAccess<'_>) -> Result<(), TickError> {
        held.access(&self.state).expect("Tick").check_trusted()
    }

    pub(crate) fn condition_held(
        &self,
        held: &mut TurnAccess<'_>,
    ) -> Result<Option<WaitOutcome>, TickError> {
        held.access(&self.state).expect("Tick").immediate()
    }

    /// The authority is resolved under the actual holding and Tick Turns.
    pub(crate) fn authorize_held(
        &self,
        held: &mut TurnAccess<'_>,
        holding: HoldingAccess<SignPermit>,
        required: Option<SignRights>,
    ) -> Result<(), GrantError> {
        let permit = holding.resolve(held)?;
        held.access(&self.state)
            .expect("Tick")
            .authorize(permit, required.unwrap_or(permit.rights()))
    }

    pub(crate) fn raise_held(
        &self,
        held: &mut TurnAccess<'_>,
        holding: HoldingAccess<SignPermit>,
    ) -> Result<(), GrantError> {
        self.authorize_held(held, holding, Some(SignRights::RAISE))?;
        Ok(held.access(&self.state).expect("Tick").raise()?)
    }

    pub(crate) fn lower_held(
        &self,
        held: &mut TurnAccess<'_>,
        holding: HoldingAccess<SignPermit>,
    ) -> Result<bool, GrantError> {
        self.authorize_held(held, holding, Some(SignRights::LOWER))?;
        Ok(held.access(&self.state).expect("Tick").lower()?)
    }

    pub(crate) fn reserve_observation(
        &self,
        held: &mut TurnAccess<'_>,
        member: Member,
    ) -> Result<RegistrationId, WaitError> {
        let state = held.access(&self.state).expect("Tick");
        let source = state.identity().source_id();
        state.links.reserve(source, member)
    }

    /// Only exact registration operations, never the level or index fields.
    pub(crate) fn observation_table<'a>(
        &'a self,
        held: &'a mut TurnAccess<'_>,
    ) -> &'a mut dyn LocalTable {
        &mut held.access(&self.state).expect("Tick").links
    }

    pub(crate) fn locate_observation(
        &self,
        local: RegistrationId,
        member: Member,
    ) -> Result<Result<Option<Registration>, WaitError>, TurnAcquireError> {
        self.state
            .acquire(|state| state.links.linked_grant(local, member))
    }

    /// Publish one level notification. A subsequent raise coalesces with it.
    pub fn raise(&self) -> Result<(), TickError> {
        self.state.acquire(|state| {
            state.check_trusted()?;
            state.raise()
        })?
    }

    /// Atomically observe and consume the current notification.
    pub fn lower(&self) -> Result<bool, TickError> {
        self.state.acquire(|state| {
            state.check_trusted()?;
            state.lower()
        })?
    }

    /// Permanently close the trusted source. Accepted waits remain serviceable.
    pub fn shut(&self) -> Result<(), TickError> {
        self.state.acquire(|state| {
            state.check_trusted()?;
            state.shut();
            Ok(())
        })?
    }
}

impl<const CAPACITY: usize> Default for Tick<CAPACITY> {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Level {
    Quiet,
    Raised,
    Shutting,
}

impl Level {
    fn outcome(self) -> Option<WaitOutcome> {
        match self {
            Self::Quiet => None,
            Self::Raised => Some(WaitOutcome::Event),
            Self::Shutting => Some(WaitOutcome::SourceShut),
        }
    }
}

/// The source policy is fixed at construction. A managed source has a level
/// only while its exact generation is published; vacant storage is not shut.
enum Source {
    Trusted(Level),
    Managed(grant::Grants),
}

impl Source {
    fn level(&self) -> Result<Level, TickError> {
        match self {
            Self::Trusted(level) => Ok(*level),
            Self::Managed(grants) => grants.level(),
        }
    }

    fn level_mut(&mut self) -> Result<&mut Level, TickError> {
        match self {
            Self::Trusted(level) => Ok(level),
            Self::Managed(grants) => grants.level_mut(),
        }
    }

    fn generation(&self) -> NonZeroU64 {
        match self {
            Self::Trusted(_) => NonZeroU64::MIN,
            Self::Managed(grants) => grants.generation(),
        }
    }
}

/// Tick's level and its source registrations share the original Turn.
struct State<const CAPACITY: usize> {
    source: Source,
    links: Registrations<CAPACITY>,
}

impl<const CAPACITY: usize> State<CAPACITY> {
    pub(super) const fn new() -> Self {
        Self {
            source: Source::Trusted(Level::Quiet),
            links: Registrations::new(),
        }
    }

    pub(crate) fn check_trusted(&self) -> Result<(), TickError> {
        if matches!(self.source, Source::Managed(_)) {
            return Err(TickError::Denied);
        }
        Ok(())
    }

    pub(crate) fn raise(&mut self) -> Result<(), TickError> {
        let level = self.source.level_mut()?;
        if *level == Level::Shutting {
            return Err(TickError::Shutting);
        }
        *level = Level::Raised;
        Ok(())
    }

    pub(crate) fn lower(&mut self) -> Result<bool, TickError> {
        let level = self.source.level_mut()?;
        match *level {
            Level::Shutting => Err(TickError::Shutting),
            Level::Raised => {
                *level = Level::Quiet;
                Ok(true)
            }
            Level::Quiet => Ok(false),
        }
    }

    pub(super) fn shut(&mut self) {
        *self.source.level_mut().expect("published source") = Level::Shutting;
    }

    pub(crate) fn identity(&self) -> TickId {
        self.identity_for(self.source.generation())
    }

    pub(super) fn identity_for(&self, generation: NonZeroU64) -> TickId {
        TickId {
            owner: ptr::from_ref(self).addr(),
            generation,
        }
    }

    pub(super) fn has_waits(&self) -> bool {
        self.links.has_waits()
    }

    pub(crate) fn immediate(&self) -> Result<Option<WaitOutcome>, TickError> {
        Ok(self.source.level()?.outcome())
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/sign/tick.rs"]
mod tests;
