//! Source-local registration, one winning decision and exact retirement.

use core::num::NonZeroU64;
#[cfg(limen_target)]
use core::ptr;

use super::{SignId, TickId, deadlines::TockId};
use crate::{basis::pend::Registration, metal::sync::treaty::TurnAcquireError};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SourceId {
    Tick(TickId),
    #[cfg(limen_target)]
    Copy {
        queue: crate::basis::copy::QueueId,
        owner: usize,
    },
}

impl SourceId {
    #[cfg(limen_target)]
    fn generation(self) -> NonZeroU64 {
        match self {
            Self::Tick(id) => id.generation(),
            Self::Copy { queue, .. } => queue.observation_generation(),
        }
    }
}

/// Exact registration in the resident owner of one source.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ObservationId {
    owner: SourceId,
    slot: usize,
    pub(super) generation: NonZeroU64,
}

impl ObservationId {
    pub(crate) fn source(self) -> SourceId {
        self.owner
    }
}

/// The unique result of a direct source wait.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WaitOutcome {
    /// The original source condition was eligible at resolution.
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

pub use WaitOutcome as TickOutcome;

/// The original finite comparison in its clock owner's shared deadline index.
/// A Tock keeps this registration until the index has released the exact entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ObservationDeadline {
    pub(crate) sign: SignId,
    pub(crate) registration: TockId,
    pub(crate) count: u64,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Timing {
    Untimed,
    Registered(ObservationDeadline),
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

pub(super) struct Record<Target> {
    pub(super) generation: NonZeroU64,
    slot: Slot<Target>,
}

pub(crate) struct Tocks<Target, const CAPACITY: usize> {
    source: Option<SourceId>,
    pub(super) records: [Record<Target>; CAPACITY],
    unused: usize,
    free: Option<usize>,
    cursor: usize,
    armed: usize,
    resolved: usize,
    listeners: usize,
    // All finite waits remain reachable from their original service cursor.
    clock: Option<(SignId, usize)>,
}

impl<Target: Copy + Eq, const CAPACITY: usize> Tocks<Target, CAPACITY> {
    pub(crate) const fn new() -> Self {
        Self {
            source: None,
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

    fn id(&self, slot: usize) -> ObservationId {
        ObservationId {
            owner: self.source.expect("active observation source"),
            slot,
            generation: self.records[slot].generation,
        }
    }

    pub(crate) fn arm(
        &mut self,
        source: SourceId,
        target: Target,
    ) -> Result<ObservationId, TickError> {
        if self.source.is_some_and(|original| original != source) {
            return Err(TickError::Gone);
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
        self.source = Some(source);
        self.armed += 1;
        Ok(self.id(slot))
    }

    fn original(&self, id: ObservationId, target: Target) -> Result<Slot<Target>, TickError> {
        let record = self.records.get(id.slot).ok_or(TickError::Gone)?;
        if Some(id.source()) != self.source || id.generation != record.generation {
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
    #[cfg(limen_target)]
    pub(crate) fn check_wait(&self, id: ObservationId, target: Target) -> Result<(), TickError> {
        self.original(id, target).map(|_| ())
    }

    pub(crate) fn clock(&self) -> Option<SignId> {
        self.clock.map(|(sign, _)| sign)
    }

    /// Attach the index registration before the joint Arm releases its Turns.
    pub(crate) fn bind_deadline(
        &mut self,
        id: ObservationId,
        target: Target,
        deadline: ObservationDeadline,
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

    #[cfg(limen_target)]
    pub(crate) fn use_target(&self, wait: ObservationId) -> crate::basis::pend::UseTarget {
        crate::basis::pend::UseTarget::source_observation(
            ptr::from_ref(&self.records[wait.slot]).addr(),
            wait.source().generation(),
            wait.generation,
        )
    }

    #[cfg(limen_target)]
    pub(crate) fn bind_grant(&mut self, wait: ObservationId, target: Target, grant: Registration) {
        let Ok(Slot::Armed(mut observation)) = self.original(wait, target) else {
            unreachable!("newly published observation registration");
        };
        assert!(observation.grant.replace(grant).is_none());
        self.records[wait.slot].slot = Slot::Armed(observation);
        self.listeners += 1;
    }

    #[cfg(limen_target)]
    pub(crate) fn grant(
        &self,
        wait: ObservationId,
        target: Target,
    ) -> Result<Option<Registration>, TickError> {
        match self.original(wait, target)? {
            Slot::Armed(observation) | Slot::Resolved(observation, _) => Ok(observation.grant),
            _ => unreachable!("original live Tock"),
        }
    }

    fn timing(&self, id: ObservationId, target: Target) -> Result<Timing, TickError> {
        match self.original(id, target)? {
            Slot::Armed(observation) | Slot::Resolved(observation, _) => Ok(observation.timing),
            _ => unreachable!("original live Tock"),
        }
    }

    pub(crate) fn deadline(
        &self,
        id: ObservationId,
        target: Target,
    ) -> Result<Option<ObservationDeadline>, TickError> {
        Ok(match self.timing(id, target)? {
            Timing::Registered(deadline) => Some(deadline),
            Timing::Untimed | Timing::Cleared(_) => None,
        })
    }

    pub(crate) fn service_clock(
        &self,
        id: ObservationId,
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
        id: ObservationId,
        target: Target,
        deadline: ObservationDeadline,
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
        id: ObservationId,
        target: Target,
        deadline: ObservationDeadline,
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
    pub(crate) fn unarm(&mut self, id: ObservationId, target: Target) -> Result<(), TickError> {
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
        self.clear_source();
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
        id: ObservationId,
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

    pub(crate) fn needs_service(&self, source_ready: bool) -> bool {
        self.resolved != 0 || (self.armed != 0 && source_ready)
    }

    #[cfg(limen_target)]
    pub(crate) fn source_id(&self) -> Option<SourceId> {
        self.source
    }

    pub(crate) fn has_waits(&self) -> bool {
        self.armed != 0 || self.resolved != 0
    }

    fn clear_source(&mut self) {
        if !self.has_waits() {
            self.source = None;
        }
    }

    /// Move the cursor without selecting a winner. For a retained branch use
    /// the caller must plan and protect its exact branch before resolving.
    pub(crate) fn candidate(
        &mut self,
        source_ready: bool,
    ) -> Option<(ObservationId, Target, Option<Registration>)> {
        if !self.needs_service(source_ready) && self.listeners == 0 {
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

    pub(crate) fn resolve_source(
        &mut self,
        id: ObservationId,
        target: Target,
        ready: Option<TickOutcome>,
    ) -> Result<Option<TickOutcome>, TickError> {
        match self.original(id, target)? {
            Slot::Armed(observation) => {
                if let Some(outcome) = ready {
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

    /// Finish only after the original target can receive the exact winner.
    pub(crate) fn retire(&mut self, id: ObservationId, target: Target) -> Result<(), TickError> {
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
        self.clear_source();
        Ok(())
    }
}
