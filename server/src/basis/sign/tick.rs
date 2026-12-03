//! Resident Tick notifications and their single-source Tocks.

use core::{num::NonZeroU64, ptr};

#[cfg(test)]
use super::{ObservationDeadline as TickDeadline, SignId};
use super::{ObservationId as TickWaitId, ObservationOwner, TickError, TickOutcome, Tocks};
use crate::basis::pend::Registration;
use crate::metal::sync::treaty::TurnLock;

/// One exact incarnation of a resident Tick. A locator grants no operation rights.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TickId {
    owner: usize,
    generation: NonZeroU64,
}

impl TickId {
    pub(crate) fn generation(self) -> NonZeroU64 {
        self.generation
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TickArm {
    Immediate(TickOutcome),
    Armed(TickWaitId),
}

/// A coalescing notification. `new` supplies a trusted Kernel source.
/// `with_grants` supplies reusable storage for Pend-authorized Ticks.
/// A direct wait borrows a resident Tick. Its Tocks, observation capacity and
/// settlement candidates stay available after the waiting Unit leaves the CPU.
pub struct Tick<const CAPACITY: usize, Target> {
    pub(crate) state: TurnLock<Observations<Target, CAPACITY>>,
}

impl<const CAPACITY: usize, Target: Copy + Eq> Tick<CAPACITY, Target> {
    pub const fn new() -> Self {
        Self {
            state: TurnLock::new(Observations::new()),
        }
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

impl<const CAPACITY: usize, Target: Copy + Eq> Default for Tick<CAPACITY, Target> {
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
    fn outcome(self) -> Option<TickOutcome> {
        match self {
            Self::Quiet => None,
            Self::Raised => Some(TickOutcome::Event),
            Self::Shutting => Some(TickOutcome::SourceShut),
        }
    }
}

/// The source policy is fixed at construction. A managed source has a level
/// only while its exact generation is published; vacant storage is not shut.
pub(super) enum Source {
    Trusted(Level),
    Managed(super::grant::Grants),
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

/// Tick's level and the exact local Tocks share the original Turn.
pub(crate) struct Observations<Target, const CAPACITY: usize> {
    pub(super) source: Source,
    pub(crate) tocks: Tocks<Target, CAPACITY>,
}

impl<Target: Copy + Eq, const CAPACITY: usize> Observations<Target, CAPACITY> {
    pub(super) const fn new() -> Self {
        Self {
            source: Source::Trusted(Level::Quiet),
            tocks: Tocks::new(),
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
        self.tocks.has_waits()
    }

    pub(crate) fn immediate(&self) -> Result<Option<TickOutcome>, TickError> {
        Ok(self.source.level()?.outcome())
    }

    pub(crate) fn arm(&mut self, target: Target) -> Result<TickArm, TickError> {
        if let Some(outcome) = self.immediate()? {
            return Ok(TickArm::Immediate(outcome));
        }
        let source = ObservationOwner::Tick(self.identity());
        Ok(TickArm::Armed(self.tocks.arm(source, target)?))
    }

    pub(crate) fn needs_service(&self) -> bool {
        self.tocks
            .needs_service(matches!(self.immediate(), Ok(Some(_))))
    }

    pub(crate) fn candidate(&mut self) -> Option<(TickWaitId, Target, Option<Registration>)> {
        self.tocks
            .candidate(matches!(self.immediate(), Ok(Some(_))))
    }

    pub(crate) fn resolve_level(
        &mut self,
        id: TickWaitId,
        target: Target,
    ) -> Result<Option<TickOutcome>, TickError> {
        let ready = self.immediate()?;
        self.tocks.resolve_source(id, target, ready)
    }

    #[cfg(test)]
    fn probe(&mut self) -> Option<(TickWaitId, Target, TickOutcome)> {
        let (id, target, grant) = self.candidate()?;
        assert!(grant.is_none());
        self.resolve_level(id, target)
            .ok()?
            .map(|outcome| (id, target, outcome))
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/sign/tick.rs"]
mod tests;
