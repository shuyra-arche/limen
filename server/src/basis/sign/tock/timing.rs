//! Relation to the original deadline entry; the deadline index owns its actual slot.
use super::{Decision, TockId, Tocks, WaitError, WaitOutcome};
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
        let clock = self.clock();
        let observation = self.original_mut(id, target)?;
        if observation.decision.is_some() || observation.timing != Timing::Untimed {
            return Err(WaitError::State);
        }
        if clock.is_some_and(|sign| sign != deadline.sign) {
            return Err(WaitError::Gone);
        }
        observation.timing = Timing::Registered(deadline);
        let (_, registrations) = self.clock.get_or_insert((deadline.sign, 0));
        *registrations += 1;
        Ok(())
    }

    fn timing(&self, id: TockId, target: Target) -> Result<Timing, WaitError> {
        Ok(self.original(id, target)?.timing)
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
        let winner = self.decide(id, target, |wait| {
            if wait.timing != Timing::Registered(deadline) {
                return Err(WaitError::Gone);
            }
            if lower < deadline.count {
                return Err(WaitError::State);
            }
            Ok(Decision::TimedOut)
        })?;
        Ok(winner.result().outcome)
    }

    /// The caller withdrew this exact heap or Due registration under the
    /// same protection. The unique winner remains pending Room settlement.
    pub(crate) fn clear_deadline(
        &mut self,
        id: TockId,
        target: Target,
        deadline: ObservationDeadline,
    ) -> Result<(), WaitError> {
        let observation = self.original_mut(id, target)?;
        if observation.decision.is_none() {
            return Err(WaitError::State);
        }
        if observation.timing != Timing::Registered(deadline) {
            return Err(WaitError::Gone);
        }
        observation.timing = Timing::Cleared(deadline.sign);
        Ok(())
    }
}
