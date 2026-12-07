//! Queue admission, message transitions and logical capacity ownership.

mod index;
mod retirement;

pub use retirement::CloseProgress;
pub(crate) use retirement::CloseStep;

use self::index::Positions;
use core::ptr;

use crate::{
    basis::pend::{HOLDING_PINS, HOLDING_TURNS, HoldingAccess},
    metal::{
        identity::treaty::{Generation, Key, Slot as Index},
        sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnWorkspace},
    },
};

use super::{Bytes, Error, Permit, PullKey, QueueId, Rights, receive::Claim};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReservationId(pub(super) Key<QueueId>);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MessageId(pub(super) Key<QueueId>);
impl MessageId {
    pub(crate) fn queue(self) -> QueueId {
        self.0.scope()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    pub message_bytes: usize,
    pub queued_bytes: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QueueStatus {
    Empty,
    Waiting,
    Ready { message: MessageId, length: usize },
    Claimed,
    Shutting,
}

#[derive(Clone, Copy)]
pub(crate) enum Message {
    Inline(Bytes),
    Payload(super::PayloadRef),
}

impl Message {
    pub(crate) fn length(self) -> usize {
        match self {
            Self::Inline(bytes) => bytes.as_slice().len(),
            Self::Payload(payload) => payload.length(),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Entry<D> {
    Reserved(HoldingAccess<Permit>),
    Published(Message),
    Claimed(Message, Claim<D>),
}

#[derive(Clone, Copy)]
enum Phase {
    Vacant {
        previous: Option<Generation>,
    },
    Open {
        generation: Generation,
        limits: Limits,
    },
    Closing {
        generation: Generation,
    },
    Exhausted,
}

pub(super) struct Observers {
    pub(super) owner: usize,
    pub(super) retained: core::num::NonZeroUsize,
}

pub(super) struct State<const N: usize, D> {
    phase: Phase,
    positions: Positions<N, D>,
    bytes: usize,
    scan: usize,
    pub(super) observers: Option<Observers>,
}

pub struct Queue<const N: usize, D>(pub(super) TurnLock<State<N, D>>);

/// Trusted lifecycle authority for the original resident queue.
pub struct QueueOwner<const N: usize, D: 'static> {
    pub(super) queue: &'static Queue<N, D>,
    pub(super) id: QueueId,
}

impl<const N: usize, D: Copy> Queue<N, D> {
    pub(crate) fn plan<'a>(&'a self, plan: &mut crate::metal::sync::treaty::TurnPlan<'a, '_>) {
        plan.insert(&self.0).expect("original Copy queue");
    }

    pub const fn new() -> Self {
        Self(TurnLock::new(State {
            phase: Phase::Vacant { previous: None },
            positions: Positions::new(),
            bytes: 0,
            scan: 0,
            observers: None,
        }))
    }

    pub fn create(&'static self, limits: Limits) -> Result<QueueOwner<N, D>, Error> {
        if N == 0
            || Index::new(N - 1).is_none()
            || limits.message_bytes == 0
            || limits.queued_bytes < limits.message_bytes
        {
            return Err(Error::Capacity);
        }
        self.0.acquire(|state| {
            let previous = match state.phase {
                Phase::Vacant { previous } => previous,
                Phase::Exhausted => return Err(Error::Exhausted),
                Phase::Open { .. } | Phase::Closing { .. } => return Err(Error::Conflict),
            };
            let generation = Generation::next(previous).ok_or(Error::Exhausted)?;
            if previous.is_none() {
                state.positions.initialize();
            }
            state.phase = Phase::Open { generation, limits };
            state.scan = 0;
            Ok(QueueOwner {
                queue: self,
                id: QueueId {
                    position: ptr::from_ref(self).addr(),
                    generation,
                },
            })
        })?
    }

    pub(super) fn locked<'a>(
        &'a self,
        held: &'a mut TurnAccess<'_>,
        id: QueueId,
    ) -> Result<&'a mut State<N, D>, Error> {
        let state = held.access(&self.0).expect("original Copy queue");
        self.check(state, id)?;
        Ok(state)
    }

    pub(super) fn check(&self, state: &State<N, D>, id: QueueId) -> Result<(), Error> {
        if !self.owns(id) || state.generation() != Some(id.generation) {
            return Err(Error::Gone);
        }
        Ok(())
    }

    pub(super) fn owns(&self, id: QueueId) -> bool {
        id.position == ptr::from_ref(self).addr()
    }

    pub(super) fn with_right<R>(
        &self,
        id: QueueId,
        permit: HoldingAccess<Permit>,
        right: Rights,
        mode: TurnMode,
        apply: impl FnOnce(&mut State<N, D>) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let mut work = TurnWorkspace::<{ 1 + HOLDING_TURNS }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        plan.insert(&self.0).expect("original Copy queue");
        permit.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            permit.resolve(held)?.check(id, right)?;
            apply(self.locked(held, id)?)
        })?
    }

    /// Reserve the original FIFO position and physical slot before copying.
    pub fn reserve(
        &self,
        id: QueueId,
        producer: HoldingAccess<Permit>,
        length: usize,
        mode: TurnMode,
    ) -> Result<ReservationId, Error> {
        self.with_right(id, producer, Rights::PUSH, mode, |state| {
            let (position, generation, bytes) =
                state.reservation(length)?.ok_or(Error::Capacity)?;
            state
                .positions
                .append(position, generation, length, Entry::Reserved(producer));
            state.bytes = bytes;
            Ok(ReservationId(Key::new(
                id,
                position,
                generation,
            )))
        })
    }

    /// Copy a bounded kernel slice outside the queue Turn, then publish the
    /// immutable result at the original reservation. A stale writer owns
    /// only its private temporary value and cannot touch a reused queue slot.
    pub fn publish(
        &self,
        reservation: ReservationId,
        producer: HoldingAccess<Permit>,
        input: &[u8],
        mode: TurnMode,
    ) -> Result<MessageId, Error> {
        let bytes = Bytes::from_slice(input)?;
        let key = reservation.0;
        self.with_right(key.scope(), producer, Rights::PUSH, mode, |state| {
            state.open()?;
            state.check_reserved(key, producer, input.len())?;
            state.publish_reserved(key, Message::Inline(bytes));
            Ok(MessageId(key))
        })
    }

    /// The original producer can abandon a reservation even after revoke.
    pub fn cancel(
        &self,
        reservation: ReservationId,
        producer: HoldingAccess<Permit>,
    ) -> Result<(), Error> {
        let key = reservation.0;
        self.0.acquire(|state| {
            self.check(state, key.scope())?;
            if !matches!(*state.entry(key)?, Entry::Reserved(found) if found == producer) {
                return Err(Error::Conflict);
            }
            state.remove(key);
            Ok(())
        })?
    }

    pub fn peek(
        &self,
        id: QueueId,
        permit: HoldingAccess<Permit>,
        mode: TurnMode,
    ) -> Result<QueueStatus, Error> {
        self.with_right(id, permit, Rights::PEEK, mode, |state| {
            if state.closing() {
                return Ok(QueueStatus::Shutting);
            }
            let Some(key) = state.front(id) else {
                return Ok(QueueStatus::Empty);
            };
            Ok(match *state.entry(key)? {
                Entry::Reserved(_) => QueueStatus::Waiting,
                Entry::Published(message) => QueueStatus::Ready {
                    message: MessageId(key),
                    length: message.length(),
                },
                Entry::Claimed(..) => QueueStatus::Claimed,
            })
        })
    }

    pub fn delete(
        &self,
        id: QueueId,
        permit: HoldingAccess<Permit>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.with_right(id, permit, Rights::DELETE, mode, |state| {
            state.close();
            Ok(())
        })
    }
}

impl<const N: usize, D: Copy> Default for Queue<N, D> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize, D: Copy> State<N, D> {
    pub(super) fn reservation(
        &self,
        length: usize,
    ) -> Result<Option<(Index, Generation, usize)>, Error> {
        let limits = self.open()?;
        if length > limits.message_bytes {
            return Err(Error::Capacity);
        }
        let Some(bytes) = self
            .bytes
            .checked_add(length)
            .filter(|bytes| *bytes <= limits.queued_bytes)
        else {
            return Ok(None);
        };
        Ok(self
            .positions
            .candidate()?
            .map(|(slot, generation)| (slot, generation, bytes)))
    }

    fn generation(&self) -> Option<Generation> {
        match self.phase {
            Phase::Open { generation, .. } | Phase::Closing { generation } => Some(generation),
            Phase::Vacant { .. } | Phase::Exhausted => None,
        }
    }

    pub(super) fn open(&self) -> Result<Limits, Error> {
        match self.phase {
            Phase::Open { limits, .. } => Ok(limits),
            Phase::Closing { .. } => Err(Error::Shutting),
            Phase::Vacant { .. } | Phase::Exhausted => Err(Error::Gone),
        }
    }

    pub(super) fn closing(&self) -> bool {
        matches!(self.phase, Phase::Closing { .. })
    }

    fn close(&mut self) {
        match self.phase {
            Phase::Open { generation, .. } => self.phase = Phase::Closing { generation },
            Phase::Closing { .. } => {}
            Phase::Vacant { .. } | Phase::Exhausted => unreachable!("live queue"),
        }
    }

    pub(super) fn has_observations(&self) -> bool {
        self.observers.is_some()
    }

    pub(super) fn retire(&mut self) {
        let Phase::Closing { generation } = self.phase else {
            unreachable!("closing queue");
        };
        assert!(self.positions.is_empty() && self.bytes == 0 && !self.has_observations());
        self.phase = if Generation::next(Some(generation)).is_some() {
            Phase::Vacant {
                previous: Some(generation),
            }
        } else {
            Phase::Exhausted
        };
    }

    pub(super) fn front(&self, id: QueueId) -> Option<Key<QueueId>> {
        self.positions.front(id)
    }

    pub(super) fn entry(&self, key: Key<QueueId>) -> Result<&Entry<D>, Error> {
        self.positions.get(key).map(|(_, entry)| entry)
    }

    pub(super) fn check_reserved(
        &self,
        key: Key<QueueId>,
        producer: HoldingAccess<Permit>,
        length: usize,
    ) -> Result<(), Error> {
        let (bytes, entry) = self.positions.get(key)?;
        if bytes != length || !matches!(*entry, Entry::Reserved(found) if found == producer) {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    pub(super) fn publish_reserved(&mut self, key: Key<QueueId>, message: Message) {
        assert!(matches!(
            self.entry(key).expect("preflighted reservation"),
            Entry::Reserved(_)
        ));
        self.positions.replace(key, Entry::Published(message));
    }

    pub(super) fn promote(&mut self, key: Key<QueueId>, message: Message) {
        assert_eq!(self.front(key.scope()), Some(key));
        assert!(matches!(
            self.entry(key).expect("preflighted head"),
            Entry::Published(Message::Inline(_))
        ));
        self.positions.replace(key, Entry::Published(message));
    }

    pub(super) fn claim(&mut self, key: Key<QueueId>, message: Message, claim: Claim<D>) {
        assert_eq!(self.front(key.scope()), Some(key));
        assert!(matches!(
            self.entry(key).expect("preflighted head"),
            Entry::Published(_)
        ));
        self.positions.replace(key, Entry::Claimed(message, claim));
    }

    pub(super) fn restore_claim(&mut self, key: Key<QueueId>, request: PullKey) {
        assert_eq!(self.front(key.scope()), Some(key));
        let Entry::Claimed(message, claim) = *self.entry(key).expect("original claim") else {
            unreachable!("preflighted claim");
        };
        assert!(request == claim.request);
        self.positions.replace(key, Entry::Published(message));
    }

    pub(super) fn remove(&mut self, key: Key<QueueId>) {
        self.bytes -= self.positions.remove(key);
    }
}
