use core::ptr;

use crate::{
    basis::pend::{BranchRevoker, DirectSlot, HOLDING_TURNS, HoldingAccess},
    metal::{
        identity::treaty::{Generation, Key, Slot as Index},
        sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnWorkspace},
    },
};

use super::{Bytes, Error, Permit, QueueId, Rights, receive::Claim};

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
    #[cfg(limen_target)]
    Payload(super::PayloadRef),
}

impl Message {
    pub(crate) fn length(self) -> usize {
        match self {
            Self::Inline(bytes) => bytes.as_slice().len(),
            #[cfg(limen_target)]
            Self::Payload(payload) => payload.length(),
        }
    }
}

pub(super) enum Entry<D> {
    Vacant,
    Reserved(HoldingAccess<Permit>),
    Published(Message),
    Claimed(Message, Claim<D>),
}

pub(super) struct Position<D> {
    generation: Option<Generation>,
    pub(super) bytes: usize,
    pub(super) entry: Entry<D>,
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

#[cfg(limen_target)]
pub(super) struct Observers {
    pub(super) owner: usize,
    pub(super) retained: core::num::NonZeroUsize,
}

pub(super) struct State<const N: usize, D> {
    phase: Phase,
    positions: [Position<D>; N],
    order: [usize; N],
    len: usize,
    bytes: usize,
    scan: usize,
    #[cfg(limen_target)]
    pub(super) observers: Option<Observers>,
}

pub struct Queue<const N: usize, D>(pub(super) TurnLock<State<N, D>>);

/// Trusted lifecycle authority for the original resident queue.
pub struct QueueOwner<const N: usize, D: 'static> {
    queue: &'static Queue<N, D>,
    id: QueueId,
}

impl<const N: usize, D: Copy> Queue<N, D> {
    pub(crate) fn plan<'a>(&'a self, plan: &mut crate::metal::sync::treaty::TurnPlan<'a, '_>) {
        plan.insert(&self.0).expect("original Copy queue");
    }

    pub const fn new() -> Self {
        Self(TurnLock::new(State {
            phase: Phase::Vacant { previous: None },
            positions: [const {
                Position {
                    generation: None,
                    bytes: 0,
                    entry: Entry::Vacant,
                }
            }; N],
            order: [0; N],
            len: 0,
            bytes: 0,
            scan: 0,
            #[cfg(limen_target)]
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
        let mut plan = work.plan();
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
            state.positions[position] = Position {
                generation: Some(generation),
                bytes: length,
                entry: Entry::Reserved(producer),
            };
            state.order[state.len] = position;
            state.len += 1;
            state.bytes = bytes;
            Ok(ReservationId(Key::new(
                id,
                Index::new(position).expect("admitted capacity"),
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
            let position = state.position(key)?;
            if position.bytes != input.len()
                || !matches!(position.entry, Entry::Reserved(found) if found == producer)
            {
                return Err(Error::Conflict);
            }
            position.entry = Entry::Published(Message::Inline(bytes));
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
            if !matches!(state.position(key)?.entry, Entry::Reserved(found) if found == producer) {
                return Err(Error::Conflict);
            }
            state.remove(key);
            Ok(())
        })?
    }

    /// Discover and settle one reservation whose original authority ended.
    /// The fair cursor advances on every probe, including an empty position.
    pub fn advance_producer(&self, id: QueueId, mode: TurnMode) -> Result<bool, Error> {
        let candidate = self.0.acquire(|state| {
            self.check(state, id)?;
            let index = state.scan;
            state.scan = (index + 1) % N;
            let position = &state.positions[index];
            Ok::<_, Error>(match position.entry {
                Entry::Reserved(producer) => Some((state.key(id, index), producer)),
                _ => None,
            })
        })??;
        let Some((key, producer)) = candidate else {
            return Ok(false);
        };
        let mut work = TurnWorkspace::<{ 1 + HOLDING_TURNS }>::new();
        let mut plan = work.plan();
        plan.insert(&self.0).expect("original queue");
        let discovered = producer.plan(&mut plan);
        plan.acquire(mode, |held| {
            let authority = discovered.and_then(|()| producer.resolve(held));
            let state = self.locked(held, id)?;
            let Ok(original) = state.position(key) else {
                return Ok(false);
            };
            if !matches!(original.entry, Entry::Reserved(found) if producer == found) {
                return Ok(false);
            }
            match authority {
                Ok(_) => Ok(false),
                Err(
                    crate::basis::pend::Error::Revoked
                    | crate::basis::pend::Error::Receiver
                    | crate::basis::pend::Error::Exhausted,
                ) => {
                    state.remove(key);
                    Ok(true)
                }
                Err(error) => Err(error.into()),
            }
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
            let position = state.position(key)?;
            Ok(match position.entry {
                Entry::Vacant => unreachable!("occupied FIFO position"),
                Entry::Reserved(_) => QueueStatus::Waiting,
                Entry::Published(_) => QueueStatus::Ready {
                    message: MessageId(key),
                    length: position.bytes,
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

impl<const N: usize, D: Copy> QueueOwner<N, D> {
    pub fn id(&self) -> QueueId {
        self.id
    }

    pub fn issue(
        &self,
        rights: Rights,
        target: &'static DirectSlot<Permit>,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<Permit>, BranchRevoker), Error> {
        let mut work = TurnWorkspace::<3>::new();
        let mut plan = work.plan();
        plan.insert(&self.queue.0).expect("original Copy queue");
        target.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            self.queue.locked(held, self.id)?.open()?;
            Ok(target.publish(
                held,
                Permit {
                    queue: self.id,
                    rights,
                },
            )?)
        })?
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CloseProgress {
    Pending,
    Retired,
}

impl<const N: usize, D: Copy> State<N, D> {
    pub(super) fn reservation(
        &self,
        length: usize,
    ) -> Result<Option<(usize, Generation, usize)>, Error> {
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
        let position = self
            .positions
            .iter()
            .enumerate()
            .filter(|(_, position)| matches!(position.entry, Entry::Vacant))
            .find_map(|(index, position)| {
                Generation::next(position.generation).map(|generation| (index, generation, bytes))
            });
        Ok(position)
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
        #[cfg(limen_target)]
        return self.observers.is_some();
        #[cfg(not(limen_target))]
        false
    }

    pub(super) fn retire(&mut self) {
        let Phase::Closing { generation } = self.phase else {
            unreachable!("closing queue");
        };
        assert!(self.len == 0 && self.bytes == 0 && !self.has_observations());
        self.phase = if Generation::next(Some(generation)).is_some() {
            Phase::Vacant {
                previous: Some(generation),
            }
        } else {
            Phase::Exhausted
        };
    }

    pub(super) fn front(&self, id: QueueId) -> Option<Key<QueueId>> {
        (self.len != 0).then(|| self.key(id, self.order[0]))
    }

    fn key(&self, id: QueueId, index: usize) -> Key<QueueId> {
        Key::new(
            id,
            Index::new(index).expect("admitted capacity"),
            self.positions[index].generation.expect("occupied slot"),
        )
    }

    pub(super) fn position(&mut self, key: Key<QueueId>) -> Result<&mut Position<D>, Error> {
        let position = self
            .positions
            .get_mut(key.slot().index())
            .ok_or(Error::Gone)?;
        if position.generation != Some(key.generation()) || matches!(position.entry, Entry::Vacant)
        {
            return Err(Error::Gone);
        }
        Ok(position)
    }

    pub(super) fn remove(&mut self, key: Key<QueueId>) {
        let index = key.slot().index();
        let order = self.order[..self.len]
            .iter()
            .position(|entry| *entry == index)
            .expect("original FIFO membership");
        let position = &mut self.positions[index];
        assert_eq!(position.generation, Some(key.generation()));
        assert!(!matches!(position.entry, Entry::Vacant));
        self.bytes -= position.bytes;
        position.bytes = 0;
        position.entry = Entry::Vacant;
        self.order.copy_within(order + 1..self.len, order);
        self.len -= 1;
    }
}
