//! A trusted resident Tick and its single-source Tocks.

use core::{num::NonZeroU64, ptr};

use super::{SignId, deadlines::TockId};
use crate::metal::sync::treaty::{TurnAcquireError, TurnLock};

/// Identity of the resident Tick that owns an observation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct TickId(usize);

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

/// A coalescing notification supplied by a trusted Kernel owner.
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
        self.state.acquire(Observations::raise)?
    }

    /// Atomically observe and consume the current notification.
    pub fn lower(&self) -> Result<bool, TickError> {
        self.state.acquire(Observations::lower)?
    }

    /// Permanently close the trusted source. Accepted waits remain serviceable.
    pub fn shut(&self) -> Result<(), TickError> {
        self.state
            .acquire(Observations::shut)
            .map_err(TickError::from)
    }
}

impl<const CAPACITY: usize, Target: Copy + Eq> Default for Tick<CAPACITY, Target> {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Level {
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
    level: Level,
    records: [Record<Target>; CAPACITY],
    unused: usize,
    free: Option<usize>,
    cursor: usize,
    armed: usize,
    resolved: usize,
    // All finite waits must be reachable from this Tick's one service cursor.
    clock: Option<(SignId, usize)>,
}

impl<Target: Copy + Eq, const CAPACITY: usize> Observations<Target, CAPACITY> {
    const fn new() -> Self {
        Self {
            level: Level::Quiet,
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
            clock: None,
        }
    }

    fn raise(&mut self) -> Result<(), TickError> {
        if self.level == Level::Shutting {
            return Err(TickError::Shutting);
        }
        self.level = Level::Raised;
        Ok(())
    }

    fn lower(&mut self) -> Result<bool, TickError> {
        match self.level {
            Level::Shutting => Err(TickError::Shutting),
            Level::Raised => {
                self.level = Level::Quiet;
                Ok(true)
            }
            Level::Quiet => Ok(false),
        }
    }

    fn shut(&mut self) {
        self.level = Level::Shutting;
    }

    pub(crate) fn identity(&self) -> TickId {
        TickId(ptr::from_ref(self).addr())
    }

    fn id(&self, slot: usize) -> TickWaitId {
        TickWaitId {
            owner: self.identity(),
            slot,
            generation: self.records[slot].generation,
        }
    }

    pub(crate) fn immediate(&self) -> Option<TickOutcome> {
        self.level.outcome()
    }

    /// Only the caller's joint Room and Unit transition can publish this Tock.
    pub(crate) fn arm(&mut self, target: Target) -> Result<TickArm, TickError> {
        if let Some(outcome) = self.immediate() {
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
        self.resolved != 0 || (self.armed != 0 && self.level != Level::Quiet)
    }

    /// Probe at most one slot. Empty slots spend the same inspection budget
    /// as busy ones, and neither prevents the cursor from moving forward.
    pub(crate) fn probe(&mut self) -> Option<(TickWaitId, Target, TickOutcome)> {
        if !self.needs_service() {
            return None;
        }
        let slot = self.cursor;
        self.cursor = if slot + 1 == self.unused { 0 } else { slot + 1 };
        let (observation, outcome) = match self.records[slot].slot {
            Slot::Armed(observation) => {
                let outcome = self.level.outcome()?;
                self.resolve(slot, observation, outcome);
                (observation, outcome)
            }
            Slot::Resolved(observation, outcome) => (observation, outcome),
            _ => return None,
        };
        Some((self.id(slot), observation.target, outcome))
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
