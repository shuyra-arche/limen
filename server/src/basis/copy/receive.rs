use core::ptr;

use crate::{
    basis::{
        cage::{CageOwner, CopyDelivery, CopyReceive},
        pend::{HOLDING_TURNS, HoldingAccess},
    },
    metal::{
        identity::treaty::{Generation, Key},
        sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnWorkspace},
    },
};

use super::{
    CloseProgress, Error, MessageId, Permit, Queue, QueueId, Rights,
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
pub(super) struct Claim {
    request: PullKey,
    authority: HoldingAccess<Permit>,
    destination: CopyDelivery,
}

impl PullSlot {
    pub const fn new() -> Self {
        Self(TurnLock::new(PullRecord {
            generation: None,
            status: Status::Vacant,
        }))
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

impl<const N: usize> Queue<N> {
    pub fn claim(
        &self,
        id: QueueId,
        authority: HoldingAccess<Permit>,
        owner: &CageOwner,
        receive: CopyReceive,
        request: &'static PullSlot,
        mode: TurnMode,
    ) -> Result<PullKey, Error> {
        let destination = owner.copy_delivery(receive)?;
        let mut work = TurnWorkspace::<{ 3 + HOLDING_TURNS }>::new();
        let mut plan = work.plan();
        plan.insert(&self.0).expect("original Copy queue");
        plan.insert(&request.0).expect("original Pull receiver");
        authority.plan(&mut plan)?;
        destination.plan(&mut plan);
        plan.acquire(mode, |held| {
            authority.resolve(held)?.check(id, Rights::PULL)?;
            let record = held.access(&request.0).expect("original Pull receiver");
            if !matches!(record.status, Status::Vacant) {
                return Err(Error::Conflict);
            }
            let generation = Generation::next(record.generation).ok_or(Error::Exhausted)?;
            let state = self.locked(held, id)?;
            state.open()?;
            let key = state.front(id).ok_or(Error::Busy)?;
            let Entry::Published(payload) = state.position(key)?.entry else {
                return Err(Error::Busy);
            };
            if matches!(payload, Message::Inline(_)) && !destination.wants_bytes() {
                return Err(crate::basis::cage::Error::TypeMismatch.into());
            }
            destination.check(held, id, payload.length())?;
            let token = PullKey {
                slot: request,
                generation,
            };
            let claim = Claim {
                request: token,
                destination,
                authority,
            };
            self.locked(held, id)?.position(key)?.entry = Entry::Claimed(payload, claim);
            let record = held.access(&request.0).expect("original Pull");
            record.generation = Some(generation);
            record.status = Status::Pending(MessageId(key));
            Ok(token)
        })?
    }

    pub fn receive(&self, request: PullKey, mode: TurnMode) -> Result<PullOutcome, Error> {
        let message = match request.slot.0.acquire(|record| request.check(record))?? {
            Status::Finished { original, result } if self.owns(original.0.scope()) => {
                return Ok(result);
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
        });
        let (payload, claim) = match claim? {
            Ok(claim) => claim,
            Err(error) => return request.recall()?.ok_or(error),
        };
        let mut work = TurnWorkspace::<{ 8 + HOLDING_TURNS }>::new();
        let mut plan = work.plan();
        plan.insert(&self.0).expect("original Copy queue");
        plan.insert(&request.slot.0).expect("original Pull");
        claim.destination.plan(&mut plan);
        let authority = claim.authority.plan(&mut plan);
        #[cfg(limen_target)]
        if let Message::Payload(payload) = payload {
            payload.plan_delivery(&mut plan);
            if claim.destination.wants_bytes() {
                match payload.discover() {
                    Ok(snapshot) => snapshot.plan_read(&mut plan),
                    Err(error) => return request.recall()?.ok_or(error),
                }
            }
        }
        #[cfg(not(limen_target))]
        let _ = payload;
        plan.acquire(mode, |held| {
            if let Status::Finished { original, result } =
                request.check(held.access(&request.slot.0).expect("original Pull"))?
            {
                if message != original {
                    return Err(Error::Conflict);
                }
                return Ok(result);
            }
            authority?;
            claim.authority.resolve(held)?.check(id, Rights::PULL)?;
            let state = self.locked(held, id)?;
            state.open()?;
            let Entry::Claimed(payload, current) = state.position(message.0)?.entry else {
                return Err(Error::Conflict);
            };
            if current.request != request {
                return Err(Error::Conflict);
            }
            let length = payload.length();
            current.destination.check(held, id, length)?;
            match payload {
                Message::Inline(bytes) => current.destination.publish_bytes(held, bytes),
                #[cfg(limen_target)]
                Message::Payload(payload) if current.destination.wants_bytes() => {
                    let bytes = payload.copy_bytes(held)?;
                    payload.retire(held)?;
                    current.destination.publish_bytes(held, bytes);
                }
                #[cfg(limen_target)]
                Message::Payload(payload) => {
                    let [select, read] = current.destination.payload_positions(held)?;
                    let snapshot = payload.preflight(held)?;
                    let (flat, cell) = payload.roots();
                    let (_, select) = flat
                        .issue_root(held, select, snapshot.logical)
                        .expect("prepaid Flat grant");
                    let (_, read) = cell
                        .issue_root(held, read, snapshot.physical)
                        .expect("prepaid Cell grant");
                    payload.delivered(held, snapshot, select.branch_id(), read.branch_id());
                    current.destination.publish_payload(held, payload);
                }
            }
            self.locked(held, id)?.remove(message.0);
            let result = PullOutcome::Delivered(Receipt { message, length });
            request.finish(held, message, result);
            Ok(result)
        })?
    }

    fn claim_at(
        state: &mut super::queue::State<N>,
        message: Key<QueueId>,
        request: PullKey,
    ) -> Result<(Message, Claim), Error> {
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
            let position = state.position(message.0)?;
            let Entry::Claimed(payload, _) = position.entry else {
                unreachable!("checked original claim");
            };
            // Shutting prevents a new claim. The ordinary close cursor then
            // hands off physical custody with the same operation as any head.
            position.entry = Entry::Published(payload);
            request.finish(held, message, PullOutcome::Cancelled);
            Ok(PullOutcome::Cancelled)
        })?
    }

    /// Recheck one original head after a lost recovery hint. A transient
    /// lock failure retains the Claim, while permanent loss of its original
    /// admission restores the same message at the same FIFO position.
    pub fn advance_claim(&self, id: QueueId, mode: TurnMode) -> Result<bool, Error> {
        let original = self.0.acquire(|state| {
            self.check(state, id)?;
            let Some(key) = state.front(id) else {
                return Ok(None);
            };
            Ok::<_, Error>(match state.position(key)?.entry {
                Entry::Claimed(_, claim) => Some((MessageId(key), claim)),
                _ => None,
            })
        })??;
        let Some((message, claim)) = original else {
            return Ok(false);
        };
        let mut work = TurnWorkspace::<{ 3 + HOLDING_TURNS }>::new();
        let mut plan = work.plan();
        plan.insert(&self.0).expect("original Copy queue");
        plan.insert(&claim.request.slot.0)
            .expect("original Pull receiver");
        claim.destination.plan(&mut plan);
        let authority = claim.authority.plan(&mut plan);
        plan.acquire(mode, |held| {
            let state = self.locked(held, id)?;
            let Ok((payload, current)) = Self::claim_at(state, message.0, claim.request) else {
                return Ok(false);
            };
            let shutting = state.closing();
            let producer = authority.and_then(|()| current.authority.resolve(held));
            let admitted = match producer {
                Ok(permit) => {
                    permit.check(id, Rights::PULL)?;
                    true
                }
                Err(
                    crate::basis::pend::Error::Revoked
                    | crate::basis::pend::Error::Receiver
                    | crate::basis::pend::Error::Exhausted,
                ) => false,
                Err(error) => return Err(error.into()),
            };
            if !shutting && admitted {
                use crate::basis::cage::Error as CageError;
                match current.destination.check(held, id, payload.length()) {
                    Ok(()) => return Ok(false),
                    Err(
                        CageError::Cancelled
                        | CageError::Shutting
                        | CageError::StaleReceive
                        | CageError::Gone
                        | CageError::StaleBinding,
                    ) => {}
                    Err(error) => return Err(error.into()),
                }
            }
            self.locked(held, id)?.position(message.0)?.entry = Entry::Published(payload);
            claim.request.finish(held, message, PullOutcome::Cancelled);
            Ok(true)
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
