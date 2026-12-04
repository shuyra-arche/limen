use core::ptr;

use crate::{
    basis::pend::HoldingAccess,
    metal::{
        identity::treaty::{Generation, Key},
        sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
    },
};

use super::{
    CloseProgress, Error, MessageId, Permit, Queue, QueueId,
    queue::{Entry, Message},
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
enum Status {
    Vacant,
    Pending(MessageId),
    Finished {
        original: MessageId,
        result: PullOutcome,
    },
}

struct PullRecord {
    generation: Option<Generation>,
    status: Status,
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
pub(crate) struct Claim<D> {
    pub(crate) request: PullKey,
    pub(crate) authority: HoldingAccess<Permit>,
    pub(crate) destination: D,
}

impl PullSlot {
    pub const fn new() -> Self {
        Self(TurnLock::new(PullRecord {
            generation: None,
            status: Status::Vacant,
        }))
    }

    pub(crate) fn plan<'a>(&'a self, plan: &mut TurnPlan<'a, '_>) {
        plan.insert(&self.0).expect("original Pull slot");
    }
    pub(crate) fn prepare(&'static self, held: &mut TurnAccess<'_>) -> Result<PullKey, Error> {
        let record = held.access(&self.0).expect("original Pull receiver");
        if !matches!(record.status, Status::Vacant) {
            return Err(Error::Conflict);
        }
        let generation = Generation::next(record.generation).ok_or(Error::Exhausted)?;
        Ok(PullKey {
            slot: self,
            generation,
        })
    }

    /// Recover the accepted request when the claimant lost its return value.
    pub fn current(&'static self) -> Result<Option<PullKey>, Error> {
        Ok(self.0.acquire(|record| match record.status {
            Status::Vacant => None,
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
            Status::Finished { original, result } if original == message => Ok(Some(result)),
            Status::Finished { .. } => Err(Error::Conflict),
            _ => Ok(None),
        }
    }
    fn check(self, state: &PullRecord) -> Result<Status, Error> {
        if state.generation != Some(self.generation) || matches!(state.status, Status::Vacant) {
            return Err(Error::Gone);
        }
        Ok(state.status)
    }

    pub fn recall(self) -> Result<Option<PullOutcome>, Error> {
        self.slot.0.acquire(|record| {
            Ok(match self.check(record)? {
                Status::Pending(_) => None,
                Status::Finished { result, .. } => Some(result),
                Status::Vacant => unreachable!("checked Pull"),
            })
        })?
    }

    pub fn forget(self) -> Result<(), Error> {
        self.slot.0.acquire(|record| {
            if !matches!(self.check(record)?, Status::Finished { .. }) {
                return Err(Error::Busy);
            }
            record.status = Status::Vacant;
            Ok(())
        })?
    }

    fn finish(self, held: &mut TurnAccess<'_>, original: MessageId, result: PullOutcome) {
        held.access(&self.slot.0).expect("original Pull").status =
            Status::Finished { original, result };
    }
}

pub(crate) enum PullState<D> {
    Finished(PullOutcome),
    Claimed(MessageId, Message, Claim<D>),
}

impl<const N: usize, D: Copy> Queue<N, D> {
    pub(crate) fn published_head(
        &self,
        held: &mut TurnAccess<'_>,
        id: QueueId,
    ) -> Result<(MessageId, Message), Error> {
        let state = self.locked(held, id)?;
        state.open()?;
        let key = state.front(id).ok_or(Error::Busy)?;
        match state.position(key)?.entry {
            Entry::Published(payload) => Ok((MessageId(key), payload)),
            _ => Err(Error::Busy),
        }
    }

    pub(crate) fn accept_claim(
        &self,
        held: &mut TurnAccess<'_>,
        original: MessageId,
        payload: Message,
        claim: Claim<D>,
    ) {
        self.locked(held, original.0.scope())
            .expect("preflighted queue")
            .position(original.0)
            .expect("preflighted head")
            .entry = Entry::Claimed(payload, claim);
        let record = held
            .access(&claim.request.slot.0)
            .expect("preflighted Pull");
        record.generation = Some(claim.request.generation);
        record.status = Status::Pending(original);
    }

    pub(crate) fn discover_claim(&self, request: PullKey) -> Result<PullState<D>, Error> {
        let message = match request.slot.0.acquire(|record| request.check(record))?? {
            Status::Finished { original, result } if self.owns(original.0.scope()) => {
                return Ok(PullState::Finished(result));
            }
            Status::Finished { .. } => return Err(Error::Gone),
            Status::Pending(original) => original,
            Status::Vacant => unreachable!("checked Pull"),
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

    pub(crate) fn front_claim(&self, id: QueueId) -> Result<Option<(MessageId, Claim<D>)>, Error> {
        self.0.acquire(|state| {
            self.check(state, id)?;
            let Some(head) = state.front(id) else {
                return Ok(None);
            };
            Ok(match state.position(head)?.entry {
                Entry::Claimed(_, claim) => Some((MessageId(head), claim)),
                _ => None,
            })
        })?
    }

    pub(crate) fn pending_claim(
        &self,
        held: &mut TurnAccess<'_>,
        message: MessageId,
        request: PullKey,
    ) -> Result<(Message, Claim<D>), Error> {
        let state = self.locked(held, message.queue())?;
        state.open()?;
        Self::claim_at(state, message.0, request)
    }

    pub(crate) fn recovering_claim(
        &self,
        held: &mut TurnAccess<'_>,
        message: MessageId,
        request: PullKey,
    ) -> Result<Option<(bool, Message, Claim<D>)>, Error> {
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
            PullOutcome::Delivered(_) => state.remove(message.0),
            PullOutcome::Cancelled => {
                let position = state.position(message.0).expect("original claim");
                let Entry::Claimed(payload, claim) = position.entry else {
                    unreachable!("preflighted claim");
                };
                assert!(request == claim.request);
                position.entry = Entry::Published(payload);
            }
        }
        request.finish(held, message, result);
    }

    fn claim_at(
        state: &mut super::queue::State<N, D>,
        message: Key<QueueId>,
        request: PullKey,
    ) -> Result<(Message, Claim<D>), Error> {
        let Entry::Claimed(payload, claim) = state.position(message)?.entry else {
            return Err(Error::Conflict);
        };
        if claim.request != request {
            return Err(Error::Conflict);
        }
        Ok((payload, claim))
    }

    /// Abandon the exact accepted Pull. A retry uses a new Pull key and
    /// observes the original FIFO head when the queue still admits delivery.
    pub fn recover(&self, request: PullKey, mode: TurnMode) -> Result<PullOutcome, Error> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        plan.insert(&self.0).expect("original Copy queue");
        plan.insert(&request.slot.0).expect("original Pull");
        plan.acquire(mode, |held| {
            let message =
                match request.check(held.access(&request.slot.0).expect("original Pull"))? {
                    Status::Finished { original, result } if self.owns(original.0.scope()) => {
                        return Ok(result);
                    }
                    Status::Finished { .. } => return Err(Error::Gone),
                    Status::Pending(original) => original,
                    Status::Vacant => unreachable!("checked Pull"),
                };
            let state = self.locked(held, message.0.scope())?;
            Self::claim_at(state, message.0, request)?;
            // Closing preserves this FIFO head until its original custody is settled.
            self.settle_claim(held, message, request, PullOutcome::Cancelled);
            Ok(PullOutcome::Cancelled)
        })?
    }

    /// Settle one FIFO position or retire the original already closed queue.
    pub fn advance_close(&self, id: QueueId, mode: TurnMode) -> Result<CloseProgress, Error> {
        let step = self.0.acquire(|state| {
            self.check(state, id)?;
            if !state.closing() {
                return Err(Error::Scope);
            }
            let Some(key) = state.front(id) else {
                if state.has_observations() {
                    return Ok(CloseStep::Pending);
                }
                state.retire();
                return Ok(CloseStep::Complete);
            };
            match state.position(key)?.entry {
                Entry::Claimed(_, claim) => Ok(CloseStep::Claim(claim.request)),
                #[cfg(limen_target)]
                Entry::Published(Message::Payload(payload)) => {
                    Ok(CloseStep::Payload(MessageId(key), payload))
                }
                _ => {
                    state.remove(key);
                    Ok(CloseStep::Pending)
                }
            }
        })??;
        match step {
            CloseStep::Complete => Ok(CloseProgress::Retired),
            CloseStep::Pending => Ok(CloseProgress::Pending),
            CloseStep::Claim(request) => match self.recover(request, mode) {
                Ok(_) | Err(Error::Gone) => Ok(CloseProgress::Pending),
                Err(error) => Err(error),
            },
            #[cfg(limen_target)]
            CloseStep::Payload(message, payload) => {
                let mut work = TurnWorkspace::<2>::new();
                let mut plan = work.plan();
                plan.insert(&self.0).expect("original Copy queue");
                payload.plan(&mut plan);
                plan.acquire(mode, |held| {
                    let state = self.locked(held, id)?;
                    if state.front(id) != Some(message.0)
                        || !matches!(state.position(message.0)?.entry, Entry::Published(Message::Payload(found)) if found == payload)
                    {
                        return Ok(CloseProgress::Pending);
                    }
                    payload.retire(held)?;
                    self.locked(held, id)?.remove(message.0);
                    Ok(CloseProgress::Pending)
                })?
            }
        }
    }
}

enum CloseStep {
    Complete,
    Pending,
    Claim(PullKey),
    #[cfg(limen_target)]
    Payload(MessageId, super::PayloadRef),
}
