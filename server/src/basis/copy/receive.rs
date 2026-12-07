use core::ptr;

use crate::{
    basis::{cage::CopyDelivery, pend::HoldingAccess},
    metal::{
        identity::treaty::{Generation, Key},
        sync::treaty::{TurnAccess, TurnLock, TurnPlan},
    },
};

use super::{
    Error, Message, MessageId, Permit, Queue, QueueId, message::MessageState,
};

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

#[derive(Clone, Copy)]
pub(crate) struct Claim {
    pub(crate) request: PullKey,
    pub(crate) authority: HoldingAccess<Permit>,
    pub(crate) destination: CopyDelivery,
}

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
        if state.generation != Some(self.generation) || matches!(state.state, State::Vacant | State::Retired) {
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

    fn finish(self, held: &mut TurnAccess<'_>, original: MessageId, result: PullOutcome) {
        let record = held.access(&self.slot.0).expect("original Pull");
        assert!(
            record.generation == Some(self.generation)
                && matches!(record.state, State::Pending(message) if message == original)
        );
        record.state = State::Finished { original, result };
    }
}

pub(crate) enum PullState {
    Finished(PullOutcome),
    Claimed(MessageId, Message, Claim),
}

impl<const N: usize> Queue<N> {
    pub(crate) fn published_head(
        &self,
        held: &mut TurnAccess<'_>,
        id: QueueId,
    ) -> Result<(MessageId, Message), Error> {
        let state = self.locked(held, id)?;
        state.open()?;
        let key = state.front(id).ok_or(Error::Busy)?;
        match *state.entry(key)? {
            MessageState::Published(payload) => Ok((MessageId(key), payload)),
            _ => Err(Error::Busy),
        }
    }

    pub(crate) fn accept_claim(
        &self,
        held: &mut TurnAccess<'_>,
        original: MessageId,
        payload: Message,
        claim: Claim,
    ) {
        self.locked(held, original.0.scope())
            .expect("preflighted queue")
            .claim(original.0, payload, claim);
        let record = held
            .access(&claim.request.slot.0)
            .expect("preflighted Pull");
        assert!(
            matches!(record.state, State::Vacant)
                && Generation::next(record.generation) == Some(claim.request.generation)
        );
        record.generation = Some(claim.request.generation);
        record.state = State::Pending(original);
    }

    pub(crate) fn discover_claim(&self, request: PullKey) -> Result<PullState, Error> {
        let message = match request.slot.0.acquire(|record| request.check(record))?? {
            State::Finished { original, result } if self.owns(original.0.scope()) => {
                return Ok(PullState::Finished(result));
            }
            State::Finished { .. } => return Err(Error::Gone),
            State::Pending(original) => original,
            State::Vacant | State::Retired => unreachable!("checked Pull"),
        };
        let id = message.0.scope();
        if !self.owns(id) {
            return Err(Error::Gone);
        }
        let claim = self.0.acquire(|state| {
            self.check(state, id)?;
            Self::claim_at(state, message.0, request)
        })?;
        match claim {
            Ok((payload, claim)) => Ok(PullState::Claimed(message, payload, claim)),
            Err(error) => request.recall()?.map(PullState::Finished).ok_or(error),
        }
    }

    pub(crate) fn front_claim(&self, id: QueueId) -> Result<Option<(MessageId, Claim)>, Error> {
        self.0.acquire(|state| {
            self.check(state, id)?;
            let Some(head) = state.front(id) else {
                return Ok(None);
            };
            Ok(match *state.entry(head)? {
                MessageState::Claimed(_, claim) => Some((MessageId(head), claim)),
                _ => None,
            })
        })?
    }

    pub(crate) fn pending_claim(
        &self,
        held: &mut TurnAccess<'_>,
        message: MessageId,
        request: PullKey,
    ) -> Result<(Message, Claim), Error> {
        let state = self.locked(held, message.queue())?;
        state.open()?;
        Self::claim_at(state, message.0, request)
    }

    pub(crate) fn recovering_claim(
        &self,
        held: &mut TurnAccess<'_>,
        message: MessageId,
        request: PullKey,
    ) -> Result<Option<(bool, Message, Claim)>, Error> {
        let state = self.locked(held, message.queue())?;
        Ok(Self::claim_at(state, message.0, request)
            .ok()
            .map(|(payload, claim)| (state.closing(), payload, claim)))
    }

    pub(crate) fn settle_claim(
        &self,
        held: &mut TurnAccess<'_>,
        message: MessageId,
        request: PullKey,
        result: PullOutcome,
    ) {
        let state = self.locked(held, message.queue()).expect("validated queue");
        match result {
            PullOutcome::Delivered(_) => state.deliver_claim(message.0, request),
            PullOutcome::Cancelled => {
                state.restore_claim(message.0, request);
            }
        }
        request.finish(held, message, result);
    }

    fn claim_at(
        state: &mut super::queue::State<N>,
        message: Key<QueueId>,
        request: PullKey,
    ) -> Result<(Message, Claim), Error> {
        if state.front(message.scope()) != Some(message) {
            return Err(Error::Conflict);
        }
        let MessageState::Claimed(payload, claim) = *state.entry(message)? else {
            return Err(Error::Conflict);
        };
        if claim.request != request {
            return Err(Error::Conflict);
        }
        Ok((payload, claim))
    }
}
