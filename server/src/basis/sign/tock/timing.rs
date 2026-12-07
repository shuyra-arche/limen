//! Relation to the original deadline entry; the deadline index owns its actual slot.
use super::{DEADLINE_MEMBER, Decision, Slot, TockId, Tocks, WaitError, WaitOutcome};
use crate::basis::sign::{SignId, deadlines::DeadlineId};

/// The original finite comparison in its clock owner's shared deadline index.
/// A Tock keeps this registration until the index has released the exact entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ObservationDeadline {
    pub(crate) sign: SignId,
    pub(crate) registration: DeadlineId,
    pub(crate) count: u64,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Timing {
    Untimed,
    Registered(ObservationDeadline),
    /// The original index is clean. The clock still services this wait until
    /// the destination accepts the winner after its machine leave.
    Cleared(SignId),
}

impl<Target: Copy + Eq, const CAPACITY: usize> Tocks<Target, CAPACITY> {
    pub(crate) fn clock(&self) -> Option<SignId> {
        self.clock.map(|(sign, _)| sign)
    }

    /// Attach the index registration before the joint Arm releases its Turns.
    pub(crate) fn bind_deadline(
        &mut self,
        id: TockId,
        target: Target,
        deadline: ObservationDeadline,
    ) -> Result<(), WaitError> {
        let Slot::Armed(mut observation) = self.original(id, target)? else {
            return Err(WaitError::State);
        };
        if observation.timing != Timing::Untimed {
            return Err(WaitError::State);
        }
        if self.clock().is_some_and(|sign| sign != deadline.sign) {
            return Err(WaitError::Gone);
        }
        let (_, registrations) = self.clock.get_or_insert((deadline.sign, 0));
        *registrations += 1;
        observation.timing = Timing::Registered(deadline);
        assert_eq!(observation.remaining & (1_u64 << DEADLINE_MEMBER), 0);
        observation.remaining |= 1_u64 << DEADLINE_MEMBER;
        self.records[id.slot].slot = Slot::Armed(observation);
        Ok(())
    }

    fn timing(&self, id: TockId, target: Target) -> Result<Timing, WaitError> {
        match self.original(id, target)? {
            Slot::Armed(observation) | Slot::Resolved(observation, _) => Ok(observation.timing),
            _ => unreachable!("original live Tock"),
        }
    }

    pub(crate) fn deadline(
        &self,
        id: TockId,
        target: Target,
    ) -> Result<Option<ObservationDeadline>, WaitError> {
        Ok(match self.timing(id, target)? {
            Timing::Registered(deadline) => Some(deadline),
            Timing::Untimed | Timing::Cleared(_) => None,
        })
    }

    pub(crate) fn service_clock(
        &self,
        id: TockId,
        target: Target,
    ) -> Result<Option<SignId>, WaitError> {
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
        id: TockId,
        target: Target,
        deadline: ObservationDeadline,
        lower: u64,
    ) -> Result<WaitOutcome, WaitError> {
        if self.deadline(id, target)? != Some(deadline) {
            return Err(WaitError::Gone);
        }
        if lower < deadline.count {
            return Err(WaitError::State);
        }
        match self.original(id, target)? {
            Slot::Armed(observation) => {
                self.resolve(id.slot, observation, Decision::TimedOut);
                Ok(WaitOutcome::TimedOut)
            }
            Slot::Resolved(_, decision) => Ok(decision.result().outcome),
            _ => unreachable!("original live Tock"),
        }
    }

    /// The caller withdrew this exact heap or Due registration under the
    /// same protection. The unique winner remains pending Room settlement.
    pub(crate) fn clear_deadline(
        &mut self,
        id: TockId,
        target: Target,
        deadline: ObservationDeadline,
    ) -> Result<(), WaitError> {
        let Slot::Resolved(mut observation, outcome) = self.original(id, target)? else {
            return Err(WaitError::State);
        };
        if observation.timing != Timing::Registered(deadline) {
            return Err(WaitError::Gone);
        }
        observation.timing = Timing::Cleared(deadline.sign);
        assert_ne!(observation.remaining & (1_u64 << DEADLINE_MEMBER), 0);
        observation.remaining &= !(1_u64 << DEADLINE_MEMBER);
        self.records[id.slot].slot = Slot::Resolved(observation, outcome);
        Ok(())
    }
}
