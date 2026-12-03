//! Resident Tick notifications and their single-source Tocks.

use core::{num::NonZeroU64, ptr};

use super::{SignId, deadlines::TockId};
use crate::basis::pend::Registration;
use crate::metal::sync::treaty::{TurnAcquireError, TurnLock};

/// One exact incarnation of a resident Tick. A locator grants no operation rights.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TickId {
    owner: usize,
    generation: NonZeroU64,
}

impl TickId {
    #[cfg(limen_cooperative)]
    pub(crate) fn generation(self) -> NonZeroU64 {
        self.generation
    }
}

/// Identifies one observation on the exact resident Tick that accepted it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct TickWaitId {
    owner: TickId,
    slot: usize,
    generation: NonZeroU64,
}

impl TickWaitId {
    pub(crate) fn source(self) -> TickId {
        self.owner
    }
}

/// The decision of one direct wait on a single Tick.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TickOutcome {
    /// The Tick was raised when the wait resolved. Only Lower consumes it.
    Event,
    TimedOut,
    SourceShut,
    Cancelled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TickError {
    Acquire(TurnAcquireError),
    Shutting,
    Capacity,
    Denied,
    Gone,
    State,
}

impl From<TurnAcquireError> for TickError {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TickArm {
    Immediate(TickOutcome),
    Armed(TickWaitId),
}

/// A coalescing notification. `new` supplies a trusted Kernel source.
#[cfg_attr(
    limen_cooperative,
    doc = " `with_grants` supplies reusable storage for Pend-authorized Ticks."
)]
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
    #[cfg(limen_cooperative)]
    Managed(super::grant::Grants),
}

impl Source {
    fn level(&self) -> Result<Level, TickError> {
        match self {
            Self::Trusted(level) => Ok(*level),
            #[cfg(limen_cooperative)]
            Self::Managed(grants) => grants.level(),
        }
    }

    fn level_mut(&mut self) -> Result<&mut Level, TickError> {
        match self {
            Self::Trusted(level) => Ok(level),
            #[cfg(limen_cooperative)]
            Self::Managed(grants) => grants.level_mut(),
        }
    }

    fn generation(&self) -> NonZeroU64 {
        match self {
            Self::Trusted(_) => NonZeroU64::MIN,
            #[cfg(limen_cooperative)]
            Self::Managed(grants) => grants.generation(),
        }
    }
}

/// The original finite comparison in its clock owner's shared deadline index.
/// A Tock keeps this registration until the index has released the exact entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct TickDeadline {
    pub(crate) sign: SignId,
    pub(crate) registration: TockId,
    pub(crate) count: u64,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Timing {
    Untimed,
    Registered(TickDeadline),
    /// The original index is clean. The clock still services this wait until
    /// the destination accepts the winner after its machine leave.
    Cleared(SignId),
}

#[derive(Clone, Copy)]
struct Observation<Target> {
    target: Target,
    grant: Option<Registration>,
    timing: Timing,
}

#[derive(Clone, Copy)]
enum Slot<Target> {
    Vacant { next: Option<usize> },
    Armed(Observation<Target>),
    Resolved(Observation<Target>, TickOutcome),
    Retired,
}

struct Record<Target> {
    generation: NonZeroU64,
    slot: Slot<Target>,
}

/// All waits here observe this one Tick under the same Turn. Resolving a Tock
/// therefore also finishes its sole observation. Keep its slot and outcome
/// until the original target accepts settlement, including across a busy Room.
pub(crate) struct Observations<Target, const CAPACITY: usize> {
    pub(super) source: Source,
    records: [Record<Target>; CAPACITY],
    unused: usize,
    free: Option<usize>,
    cursor: usize,
    armed: usize,
    resolved: usize,
    listeners: usize,
    // All finite waits must be reachable from this Tick's one service cursor.
    clock: Option<(SignId, usize)>,
}

impl<Target: Copy + Eq, const CAPACITY: usize> Observations<Target, CAPACITY> {
    pub(super) const fn new() -> Self {
        Self {
            source: Source::Trusted(Level::Quiet),
            records: [const {
                Record {
                    generation: NonZeroU64::MIN,
                    slot: Slot::Vacant { next: None },
                }
            }; CAPACITY],
            unused: 0,
            free: None,
            cursor: 0,
            armed: 0,
            resolved: 0,
            listeners: 0,
            clock: None,
        }
    }

    pub(crate) fn check_trusted(&self) -> Result<(), TickError> {
        #[cfg(limen_cooperative)]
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

    #[cfg(limen_cooperative)]
    pub(super) fn has_waits(&self) -> bool {
        self.armed != 0 || self.resolved != 0
    }

    fn id(&self, slot: usize) -> TickWaitId {
        TickWaitId {
            owner: self.identity(),
            slot,
            generation: self.records[slot].generation,
        }
    }

    pub(crate) fn immediate(&self) -> Result<Option<TickOutcome>, TickError> {
        Ok(self.source.level()?.outcome())
    }

    /// Only the caller's joint Room and Unit transition can publish this Tock.
    pub(crate) fn arm(&mut self, target: Target) -> Result<TickArm, TickError> {
        if let Some(outcome) = self.immediate()? {
            return Ok(TickArm::Immediate(outcome));
        }
        let slot = match self.free {
            Some(slot) => {
                let Slot::Vacant { next } = self.records[slot].slot else {
                    unreachable!("free Tock");
                };
                self.free = next;
                slot
            }
            None if self.unused < CAPACITY => {
                let slot = self.unused;
                self.unused += 1;
                slot
            }
            None => return Err(TickError::Capacity),
        };
        self.records[slot].slot = Slot::Armed(Observation {
            target,
            grant: None,
            timing: Timing::Untimed,
        });
        self.armed += 1;
        Ok(TickArm::Armed(self.id(slot)))
    }

    fn original(&self, id: TickWaitId, target: Target) -> Result<Slot<Target>, TickError> {
        let record = self.records.get(id.slot).ok_or(TickError::Gone)?;
        if id.source() != self.identity() || id.generation != record.generation {
            return Err(TickError::Gone);
        }
        match record.slot {
            Slot::Armed(original) | Slot::Resolved(original, _) if target == original.target => {
                Ok(record.slot)
            }
            _ => Err(TickError::Gone),
        }
    }

    /// Validate the original live registration before committing its Unit's End.
    #[cfg(limen_cooperative)]
    pub(crate) fn check_wait(&self, id: TickWaitId, target: Target) -> Result<(), TickError> {
        self.original(id, target).map(|_| ())
    }

    pub(crate) fn clock(&self) -> Option<SignId> {
        self.clock.map(|(sign, _)| sign)
    }

    /// Attach the index registration before the joint Arm releases its Turns.
    pub(crate) fn bind_deadline(
        &mut self,
        id: TickWaitId,
        target: Target,
        deadline: TickDeadline,
    ) -> Result<(), TickError> {
        let Slot::Armed(mut observation) = self.original(id, target)? else {
            return Err(TickError::State);
        };
        if observation.timing != Timing::Untimed {
            return Err(TickError::State);
        }
        if self.clock().is_some_and(|sign| sign != deadline.sign) {
            return Err(TickError::Gone);
        }
        let (_, registrations) = self.clock.get_or_insert((deadline.sign, 0));
        *registrations += 1;
        observation.timing = Timing::Registered(deadline);
        self.records[id.slot].slot = Slot::Armed(observation);
        Ok(())
    }

    #[cfg(limen_cooperative)]
    pub(crate) fn use_target(&self, wait: TickWaitId) -> crate::basis::pend::UseTarget {
        crate::basis::pend::UseTarget::tick_wait(
            ptr::from_ref(&self.records[wait.slot]).addr(),
            wait.source().generation(),
            wait.generation,
        )
    }

    #[cfg(limen_cooperative)]
    pub(crate) fn bind_grant(&mut self, wait: TickWaitId, target: Target, grant: Registration) {
        let Ok(Slot::Armed(mut observation)) = self.original(wait, target) else {
            unreachable!("newly published listen registration");
        };
        assert!(observation.grant.replace(grant).is_none());
        self.records[wait.slot].slot = Slot::Armed(observation);
        self.listeners += 1;
    }

    #[cfg(limen_cooperative)]
    pub(crate) fn grant(
        &self,
        wait: TickWaitId,
        target: Target,
    ) -> Result<Option<Registration>, TickError> {
        match self.original(wait, target)? {
            Slot::Armed(observation) | Slot::Resolved(observation, _) => Ok(observation.grant),
            _ => unreachable!("original live Tock"),
        }
    }

    fn timing(&self, id: TickWaitId, target: Target) -> Result<Timing, TickError> {
        match self.original(id, target)? {
            Slot::Armed(observation) | Slot::Resolved(observation, _) => Ok(observation.timing),
            _ => unreachable!("original live Tock"),
        }
    }

    pub(crate) fn deadline(
        &self,
        id: TickWaitId,
        target: Target,
    ) -> Result<Option<TickDeadline>, TickError> {
        Ok(match self.timing(id, target)? {
            Timing::Registered(deadline) => Some(deadline),
            Timing::Untimed | Timing::Cleared(_) => None,
        })
    }

    pub(crate) fn service_clock(
        &self,
        id: TickWaitId,
        target: Target,
    ) -> Result<Option<SignId>, TickError> {
        Ok(match self.timing(id, target)? {
            Timing::Registered(deadline) => Some(deadline.sign),
            Timing::Cleared(sign) => Some(sign),
            Timing::Untimed => None,
        })
    }

    /// The caller supplies the Due index entry and fresh trustworthy lower
    /// bound from that same Sign's clock, under both original owners' Turns.
    pub(crate) fn expire(
        &mut self,
        id: TickWaitId,
        target: Target,
        deadline: TickDeadline,
        lower: u64,
    ) -> Result<TickOutcome, TickError> {
        if self.deadline(id, target)? != Some(deadline) {
            return Err(TickError::Gone);
        }
        if lower < deadline.count {
            return Err(TickError::State);
        }
        match self.original(id, target)? {
            Slot::Armed(observation) => {
                self.resolve(id.slot, observation, TickOutcome::TimedOut);
                Ok(TickOutcome::TimedOut)
            }
            Slot::Resolved(_, outcome) => Ok(outcome),
            _ => unreachable!("original live Tock"),
        }
    }

    /// The caller withdrew this exact heap or Due registration under the
    /// same protection. The unique winner remains pending Room settlement.
    pub(crate) fn clear_deadline(
        &mut self,
        id: TickWaitId,
        target: Target,
        deadline: TickDeadline,
    ) -> Result<(), TickError> {
        let Slot::Resolved(mut observation, outcome) = self.original(id, target)? else {
            return Err(TickError::State);
        };
        if observation.timing != Timing::Registered(deadline) {
            return Err(TickError::Gone);
        }
        observation.timing = Timing::Cleared(deadline.sign);
        self.records[id.slot].slot = Slot::Resolved(observation, outcome);
        Ok(())
    }

    /// Roll back a private arm before the enclosing joint transition publishes.
    pub(crate) fn unarm(&mut self, id: TickWaitId, target: Target) -> Result<(), TickError> {
        if !matches!(
            self.original(id, target)?,
            Slot::Armed(Observation {
                grant: None,
                timing: Timing::Untimed,
                ..
            })
        ) {
            return Err(TickError::State);
        }
        self.armed -= 1;
        self.records[id.slot].slot = Slot::Vacant {
            next: self.free.replace(id.slot),
        };
        Ok(())
    }

    fn resolve(&mut self, slot: usize, observation: Observation<Target>, outcome: TickOutcome) {
        self.records[slot].slot = Slot::Resolved(observation, outcome);
        self.armed -= 1;
        self.resolved += 1;
    }

    /// The caller holds the exact Unit or admission cancellation evidence.
    pub(crate) fn cancel(
        &mut self,
        id: TickWaitId,
        target: Target,
    ) -> Result<TickOutcome, TickError> {
        match self.original(id, target)? {
            Slot::Armed(observation) => {
                self.resolve(id.slot, observation, TickOutcome::Cancelled);
                Ok(TickOutcome::Cancelled)
            }
            Slot::Resolved(_, outcome) => Ok(outcome),
            _ => unreachable!("original live Tock"),
        }
    }

    pub(crate) fn needs_service(&self) -> bool {
        self.resolved != 0 || (self.armed != 0 && matches!(self.immediate(), Ok(Some(_))))
    }

    /// Move the cursor without selecting a winner. For a retained LISTEN use
    /// the caller must plan and protect its exact branch before resolving.
    pub(crate) fn candidate(&mut self) -> Option<(TickWaitId, Target, Option<Registration>)> {
        if !self.needs_service() && self.listeners == 0 {
            return None;
        }
        let slot = self.cursor;
        self.cursor = if slot + 1 == self.unused { 0 } else { slot + 1 };
        match self.records[slot].slot {
            Slot::Armed(observation) | Slot::Resolved(observation, _) => {
                Some((self.id(slot), observation.target, observation.grant))
            }
            _ => None,
        }
    }

    pub(crate) fn resolve_level(
        &mut self,
        id: TickWaitId,
        target: Target,
    ) -> Result<Option<TickOutcome>, TickError> {
        match self.original(id, target)? {
            Slot::Armed(observation) => {
                if let Some(outcome) = self.immediate()? {
                    self.resolve(id.slot, observation, outcome);
                    Ok(Some(outcome))
                } else {
                    Ok(None)
                }
            }
            Slot::Resolved(_, outcome) => Ok(Some(outcome)),
            _ => unreachable!("original live Tock"),
        }
    }

    #[cfg(test)]
    fn probe(&mut self) -> Option<(TickWaitId, Target, TickOutcome)> {
        let (id, target, grant) = self.candidate()?;
        assert!(grant.is_none());
        self.resolve_level(id, target)
            .ok()?
            .map(|outcome| (id, target, outcome))
    }

    /// Finish only after the original target can receive the exact winner.
    pub(crate) fn retire(&mut self, id: TickWaitId, target: Target) -> Result<(), TickError> {
        let Slot::Resolved(observation, _) = self.original(id, target)? else {
            return Err(TickError::State);
        };
        match observation.timing {
            Timing::Untimed => {}
            Timing::Registered(_) => return Err(TickError::State),
            Timing::Cleared(original) => {
                let (clock, waits) = self.clock.as_mut().expect("original finite wait");
                assert_eq!(*clock, original);
                *waits -= 1;
                if *waits == 0 {
                    self.clock = None;
                }
            }
        }
        if observation.grant.is_some() {
            self.listeners -= 1;
        }
        self.resolved -= 1;
        let record = &mut self.records[id.slot];
        record.slot = if let Some(generation) = record.generation.checked_add(1) {
            record.generation = generation;
            Slot::Vacant {
                next: self.free.replace(id.slot),
            }
        } else {
            Slot::Retired
        };
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/sign/tick.rs"]
mod tests;
