//! Original Pull request position, generation and settled history.

use core::ptr;

use crate::utils::{
    identity::treaty::Generation,
    sync::treaty::{TurnAccess, TurnLock, TurnPlan},
};

use super::{Error, MessageId};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Receipt {
    pub message: MessageId,
    pub length: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PullOutcome {
    Delivered(Receipt),
    Cancelled,
}

#[derive(Clone, Copy)]
enum State {
    Vacant,
    Retired,
    Pending(MessageId),
    Finished {
        original: MessageId,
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
    pub(crate) fn prepare(&'static self, held: &mut TurnAccess<'_>) -> Result<PullKey, Error> {
        let record = held.access(&self.0).expect("original Pull receiver");
        if matches!(record.state, State::Retired) {
            return Err(Error::IdentityExhausted);
        }
        if !matches!(record.state, State::Vacant) {
            return Err(Error::Conflict);
        }
        let generation = Generation::next(record.generation).ok_or(Error::IdentityExhausted)?;
        Ok(PullKey {
            slot: self,
            generation,
        })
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
            State::Finished { original, result } if original == message => Ok(Some(result)),
            State::Pending(original) if original == message => Ok(None),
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
        assert!(
            record.generation == Some(self.generation)
                && matches!(record.state, State::Pending(message) if message == original)
        );
        record.state = State::Finished { original, result };
    }

    pub(super) fn publish(self, held: &mut TurnAccess<'_>, original: MessageId) {
        let record = held.access(&self.slot.0).expect("preflighted Pull");
        assert!(
            matches!(record.state, State::Vacant)
                && Generation::next(record.generation) == Some(self.generation)
        );
        record.generation = Some(self.generation);
        record.state = State::Pending(original);
    }

    pub(super) fn original(self) -> Result<(MessageId, Option<PullOutcome>), Error> {
        let state = self.slot.0.acquire(|record| self.check(record))??;
        Ok(match state {
            State::Pending(original) => (original, None),
            State::Finished { original, result } => (original, Some(result)),
            State::Vacant | State::Retired => unreachable!("checked Pull"),
        })
    }
}
