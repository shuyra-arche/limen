//! Original Pull request position, generation and settled history.

use core::ptr;

use crate::utils::{
    identity::treaty::Generation,
    sync::treaty::{TurnAccess, TurnLock, TurnPlan},
};

use super::{Claim, Error, MessageId, Permit, Queue, QueueId};
use crate::basis::{
    cage::{CopyDelivery, LocalReceive},
    pend::{HoldingAccess, HoldingIdentity},
    unit::{UnitId, UnitLocator},
};

/// Equality evidence survives settlement without retaining acting authority.
#[derive(Clone, Copy)]
struct Original {
    message: MessageId,
    unit: Option<UnitId>,
    holding: HoldingIdentity,
    destination: LocalReceive,
}

pub(crate) enum PreparedPull {
    Replay(PullKey),
    Fresh(Claim),
}

/// The claimant learns only settlement. The receiving Cage owns the result.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PullOutcome {
    Delivered,
    Cancelled,
}

#[derive(Clone, Copy)]
enum State {
    Vacant,
    Retired,
    Pending(Original),
    Finished {
        original: Original,
        result: PullOutcome,
    },
}

struct PullRecord {
    generation: Option<Generation>,
    state: State,
}

/// One prepaid original Pull, independent of both the FIFO and the Cage result.
pub struct PullSlot(TurnLock<PullRecord>);

#[derive(Clone, Copy)]
pub struct PullKey {
    slot: &'static PullSlot,
    generation: Generation,
}

impl PartialEq for PullKey {
    fn eq(&self, other: &Self) -> bool {
        ptr::eq(self.slot, other.slot) && self.generation == other.generation
    }
}

impl Eq for PullKey {}

impl PullSlot {
    pub const fn new() -> Self {
        Self(TurnLock::new(PullRecord {
            generation: None,
            state: State::Vacant,
        }))
    }

    pub(crate) fn plan<'a>(&'a self, plan: &mut TurnPlan<'a, '_>) {
        plan.insert(&self.0).expect("original Pull slot");
    }

    /// Recover the accepted request when the claimant lost its return value.
    pub fn current(&'static self) -> Result<Option<PullKey>, Error> {
        Ok(self.0.acquire(|record| match record.state {
            State::Vacant | State::Retired => None,
            _ => Some(PullKey {
                slot: self,
                generation: record.generation.expect("original Pull"),
            }),
        })?)
    }
}

impl<const N: usize> Queue<N> {
    /// Compare the original parties before inspecting any later FIFO head.
    pub(crate) fn prepare_pull(
        &self,
        held: &mut TurnAccess<'_>,
        id: QueueId,
        slot: &'static PullSlot,
        unit: Option<UnitLocator>,
        authority: HoldingAccess<Permit>,
        destination: CopyDelivery,
    ) -> Result<PreparedPull, Error> {
        if !self.owns(id) {
            return Err(Error::Gone);
        }
        let record = held.access(&slot.0).expect("original Pull receiver");
        match record.state {
            State::Retired => return Err(Error::IdentityExhausted),
            State::Pending(original) | State::Finished { original, .. } => {
                if original.message.queue() != id
                    || original.unit != unit.map(UnitLocator::id)
                    || original.holding != authority.reference().identity()
                    || original.destination != destination.identity()
                {
                    return Err(Error::Conflict);
                }
                return Ok(PreparedPull::Replay(PullKey {
                    slot,
                    generation: record.generation.expect("original Pull"),
                }));
            }
            State::Vacant => {}
        }
        let generation = Generation::next(record.generation).ok_or(Error::IdentityExhausted)?;
        Ok(PreparedPull::Fresh(Claim {
            request: PullKey { slot, generation },
            unit,
            authority,
            destination,
        }))
    }
}

impl Default for PullSlot {
    fn default() -> Self {
        Self::new()
    }
}

impl PullKey {
    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        self.slot.plan(plan);
    }
    pub(crate) fn finished(
        self,
        held: &mut TurnAccess<'_>,
        message: MessageId,
    ) -> Result<Option<PullOutcome>, Error> {
        match self.check(held.access(&self.slot.0).expect("original Pull"))? {
            State::Finished { original, result } if original.message == message => Ok(Some(result)),
            State::Pending(original) if original.message == message => Ok(None),
            _ => Err(Error::Conflict),
        }
    }
    fn check(self, state: &PullRecord) -> Result<State, Error> {
        if state.generation != Some(self.generation)
            || matches!(state.state, State::Vacant | State::Retired)
        {
            return Err(Error::Gone);
        }
        Ok(state.state)
    }

    pub fn recall(self) -> Result<Option<PullOutcome>, Error> {
        self.slot.0.acquire(|record| {
            Ok(match self.check(record)? {
                State::Pending(_) => None,
                State::Finished { result, .. } => Some(result),
                State::Vacant | State::Retired => unreachable!("checked Pull"),
            })
        })?
    }

    pub fn forget(self) -> Result<(), Error> {
        self.slot.0.acquire(|record| {
            if !matches!(self.check(record)?, State::Finished { .. }) {
                return Err(Error::Busy);
            }
            record.state = if self.generation.exhausted() {
                State::Retired
            } else {
                State::Vacant
            };
            Ok(())
        })?
    }

    pub(super) fn finish(
        self,
        held: &mut TurnAccess<'_>,
        original: MessageId,
        result: PullOutcome,
    ) {
        let record = held.access(&self.slot.0).expect("original Pull");
        let State::Pending(pending) = record.state else {
            unreachable!("preflighted pending Pull");
        };
        assert!(record.generation == Some(self.generation) && pending.message == original);
        record.state = State::Finished {
            original: pending,
            result,
        };
    }

    pub(super) fn publish(self, held: &mut TurnAccess<'_>, message: MessageId, claim: Claim) {
        let record = held.access(&self.slot.0).expect("preflighted Pull");
        assert!(
            matches!(record.state, State::Vacant)
                && Generation::next(record.generation) == Some(self.generation)
        );
        record.generation = Some(self.generation);
        record.state = State::Pending(Original {
            message,
            unit: claim.unit.map(UnitLocator::id),
            holding: claim.authority.reference().identity(),
            destination: claim.destination.identity(),
        });
    }

    pub(super) fn original(self) -> Result<(MessageId, Option<PullOutcome>), Error> {
        let state = self.slot.0.acquire(|record| self.check(record))??;
        Ok(match state {
            State::Pending(original) => (original.message, None),
            State::Finished { original, result } => (original.message, Some(result)),
            State::Vacant | State::Retired => unreachable!("checked Pull"),
        })
    }
}
