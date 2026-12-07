//! Queue admission, message transitions and logical capacity ownership.

mod grants;
mod index;
mod retirement;

pub use grants::QueueGrants;
pub use retirement::CloseProgress;
pub(crate) use retirement::CloseStep;

use core::{num::NonZeroUsize, ptr};

use crate::{
    basis::pend::HoldingAccess,
    metal::{
        identity::treaty::{Generation, Key, Slot},
        sync::treaty::{TurnAccess, TurnAcquireError, TurnLock, TurnMode},
    },
};

use super::{
    Bytes, Error, INLINE_BYTES, Message, MessageId, Permit, Producer, PullKey, ReservationId,
    Rights, message::MessageState, receive::Claim,
};
use grants::Grants;
use index::Positions;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QueueId {
    pub(super) position: usize,
    pub(super) generation: Generation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    pub message_bytes: usize,
    pub queued_bytes: usize,
}

#[derive(Clone, Copy)]
enum Phase {
    Vacant {
        previous: Option<Generation>,
    },
    Occupied {
        generation: Generation,
        lifecycle: Lifecycle,
    },
    Retired,
}

#[derive(Clone, Copy)]
enum Lifecycle {
    Private(Limits),
    Open(Limits),
    Shutting,
}

struct Observers {
    owner: usize,
    retained: NonZeroUsize,
}

pub(super) struct State<const N: usize> {
    phase: Phase,
    positions: Positions<N>,
    grants: Grants,
    bytes: usize,
    scan: usize,
    observers: Option<Observers>,
}

pub struct Queue<const N: usize>(TurnLock<State<N>>);

/// Trusted lifecycle authority for the original resident queue.
pub struct QueueOwner<const N: usize> {
    pub(super) queue: &'static Queue<N>,
    pub(super) id: QueueId,
}

impl<const N: usize> Queue<N> {
    pub(crate) fn plan<'a>(&'a self, plan: &mut crate::metal::sync::treaty::TurnPlan<'a, '_>) {
        plan.insert(&self.0).expect("original Copy queue");
    }

    pub const fn new() -> Self {
        Self::with_index(Grants::inline())
    }

    pub const fn with_grants<const G: usize>(storage: &'static mut QueueGrants<G>) -> Self {
        Self::with_index(Grants::supplied(storage))
    }

    const fn with_index(grants: Grants) -> Self {
        Self(TurnLock::new(State {
            phase: Phase::Vacant { previous: None },
            positions: Positions::new(),
            grants,
            bytes: 0,
            scan: 0,
            observers: None,
        }))
    }

    pub fn create(&'static self, limits: Limits) -> Result<QueueOwner<N>, Error> {
        if N == 0
            || Slot::new(N - 1).is_none()
            || limits.message_bytes == 0
            || limits.queued_bytes < limits.message_bytes
        {
            return Err(Error::Capacity);
        }
        self.0.acquire(|state| {
            let previous = match state.phase {
                Phase::Vacant { previous } => previous,
                Phase::Retired => return Err(Error::IdentityExhausted),
                Phase::Occupied { .. } => return Err(Error::Conflict),
            };
            let generation = Generation::next(previous).ok_or(Error::IdentityExhausted)?;
            if previous.is_none() {
                state.positions.initialize();
            }
            state.grants.initialize();
            state.phase = Phase::Occupied {
                generation,
                lifecycle: Lifecycle::Private(limits),
            };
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
    ) -> Result<&'a mut State<N>, Error> {
        let state = held.access(&self.0).expect("original Copy queue");
        self.check(state, id)?;
        Ok(state)
    }

    /// Take a checked read of the exact queue without lending its raw lock.
    pub(super) fn inspect<R>(
        &self,
        id: QueueId,
        inspect: impl FnOnce(&State<N>) -> Result<R, Error>,
    ) -> Result<Result<R, Error>, TurnAcquireError> {
        self.0.acquire(|state| {
            self.check(state, id)?;
            inspect(state)
        })
    }

    fn check(&self, state: &State<N>, id: QueueId) -> Result<(), Error> {
        if !self.owns(id) || state.generation() != Some(id.generation) {
            return Err(Error::Gone);
        }
        Ok(())
    }

    pub(super) fn owns(&self, id: QueueId) -> bool {
        id.position == ptr::from_ref(self).addr()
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
            state.reserve(id, Producer::trusted(producer), length)
        })
    }

    /// Bound production is admitted only while the original Unit, holding
    /// and queue are protected. This path currently owns inline bytes only.
    pub(crate) fn reserve_bound(
        &self,
        held: &mut TurnAccess<'_>,
        id: QueueId,
        producer: Producer,
        length: usize,
    ) -> Result<ReservationId, Error> {
        assert!(producer.is_bound());
        if length == 0 || length > INLINE_BYTES {
            return Err(Error::Capacity);
        }
        producer.check(held, id)?;
        self.locked(held, id)?.reserve(id, producer, length)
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
            state.check_reserved(key, Producer::trusted(producer), input.len())?;
            state.publish_reserved(key, Message::Inline(bytes));
            Ok(MessageId(key))
        })
    }

    /// Publish only the original bound inline reservation. Direct kernel
    /// publication cannot adopt a bound reservation using the same holding.
    pub(crate) fn publish_bound(
        &self,
        held: &mut TurnAccess<'_>,
        reservation: ReservationId,
        producer: Producer,
        bytes: Bytes,
    ) -> Result<MessageId, Error> {
        assert!(producer.is_bound());
        let key = reservation.0;
        producer.check(held, key.scope())?;
        let state = self.locked(held, key.scope())?;
        state.open()?;
        state.check_reserved(key, producer, bytes.as_slice().len())?;
        state.publish_reserved(key, Message::Inline(bytes));
        Ok(MessageId(key))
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
            state.cancel_reserved(key, Producer::trusted(producer))
        })?
    }

    /// Cancel the exact bound producer after the caller revalidates its
    /// original binding and holding. Branch revocation does not prevent
    /// returning an accepted reservation.
    pub(crate) fn cancel_bound(
        &self,
        held: &mut TurnAccess<'_>,
        reservation: ReservationId,
        producer: Producer,
    ) -> Result<(), Error> {
        assert!(producer.is_bound());
        producer.require_live(held)?;
        self.locked(held, reservation.queue())?
            .cancel_reserved(reservation.0, producer)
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

impl<const N: usize> Default for Queue<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> State<N> {
    fn reserve(
        &mut self,
        id: QueueId,
        producer: Producer,
        length: usize,
    ) -> Result<ReservationId, Error> {
        let (position, generation, bytes) = self.reservation(length)?.ok_or(Error::Capacity)?;
        self.positions.append(
            position,
            generation,
            length,
            MessageState::Reserved(producer),
        );
        self.bytes = bytes;
        Ok(ReservationId(Key::new(id, position, generation)))
    }

    fn cancel_reserved(&mut self, key: Key<QueueId>, producer: Producer) -> Result<(), Error> {
        if !matches!(*self.entry(key)?, MessageState::Reserved(found) if found == producer) {
            return Err(Error::Conflict);
        }
        self.remove(key);
        Ok(())
    }

    pub(super) fn reservation(
        &self,
        length: usize,
    ) -> Result<Option<(Slot, Generation, usize)>, Error> {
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
            Phase::Occupied { generation, .. } => Some(generation),
            Phase::Vacant { .. } | Phase::Retired => None,
        }
    }

    /// The first installed root is part of publication, not a later opening
    /// of an already externally reachable queue.
    pub(super) fn check_publication(&self) -> Result<(), Error> {
        match self.phase {
            Phase::Occupied {
                lifecycle: Lifecycle::Private(_),
                ..
            } => self.grants.check_capacity(),
            Phase::Occupied {
                lifecycle: Lifecycle::Shutting,
                ..
            } => Err(Error::Shutting),
            _ => Err(Error::Conflict),
        }
    }

    pub(super) fn publish_first(&mut self, holding: HoldingAccess<Permit>) {
        let Phase::Occupied {
            generation,
            lifecycle: Lifecycle::Private(limits),
        } = self.phase
        else {
            unreachable!("preflighted private queue");
        };
        assert!(self.grants.is_empty());
        self.grants.track(holding);
        self.phase = Phase::Occupied {
            generation,
            lifecycle: Lifecycle::Open(limits),
        };
    }

    pub(super) fn check_grant_capacity(&self) -> Result<(), Error> {
        self.open()?;
        self.grants.check_capacity()
    }

    pub(super) fn track_grant(&mut self, holding: HoldingAccess<Permit>) {
        assert!(self.open().is_ok());
        self.grants.track(holding);
    }

    pub(super) fn open(&self) -> Result<Limits, Error> {
        match self.phase {
            Phase::Occupied {
                lifecycle: Lifecycle::Open(limits),
                ..
            } => Ok(limits),
            Phase::Occupied {
                lifecycle: Lifecycle::Private(_),
                ..
            } => Err(Error::Scope),
            Phase::Occupied {
                lifecycle: Lifecycle::Shutting,
                ..
            } => Err(Error::Shutting),
            Phase::Vacant { .. } | Phase::Retired => Err(Error::Gone),
        }
    }

    pub(super) fn closing(&self) -> bool {
        matches!(
            self.phase,
            Phase::Occupied {
                lifecycle: Lifecycle::Shutting,
                ..
            }
        )
    }

    fn close(&mut self) {
        match self.phase {
            Phase::Occupied { generation, .. } => {
                self.phase = Phase::Occupied {
                    generation,
                    lifecycle: Lifecycle::Shutting,
                };
            }
            Phase::Vacant { .. } | Phase::Retired => unreachable!("live queue"),
        }
    }

    fn has_observations(&self) -> bool {
        self.observers.is_some()
    }

    fn retire(&mut self) {
        let Phase::Occupied {
            generation,
            lifecycle: Lifecycle::Shutting,
        } = self.phase
        else {
            unreachable!("closing queue");
        };
        assert!(self.positions.is_empty() && self.bytes == 0 && !self.has_observations());
        // Weak grants are only discovery of this original open queue.
        // Explicit Delete may leave old Pend holdings; their original
        // generation can no longer authorize an effect on this storage.
        self.phase = if Generation::next(Some(generation)).is_some() {
            Phase::Vacant {
                previous: Some(generation),
            }
        } else {
            Phase::Retired
        };
    }

    pub(super) fn front(&self, id: QueueId) -> Option<Key<QueueId>> {
        self.positions.front(id)
    }

    pub(super) fn entry(&self, key: Key<QueueId>) -> Result<&MessageState, Error> {
        self.positions.get(key).map(|(_, entry)| entry)
    }

    pub(super) fn check_reserved(
        &self,
        key: Key<QueueId>,
        producer: Producer,
        length: usize,
    ) -> Result<(), Error> {
        let (bytes, entry) = self.positions.get(key)?;
        if bytes != length || !matches!(*entry, MessageState::Reserved(found) if found == producer)
        {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    pub(super) fn publish_reserved(&mut self, key: Key<QueueId>, message: Message) {
        let (bytes, entry) = self.positions.get(key).expect("preflighted reservation");
        assert_eq!(bytes, message.length());
        assert!(matches!(entry, MessageState::Reserved(_)));
        self.positions
            .replace(key, MessageState::Published(message));
    }

    pub(super) fn promote(&mut self, key: Key<QueueId>, message: Message) {
        assert_eq!(self.front(key.scope()), Some(key));
        let (bytes, entry) = self.positions.get(key).expect("preflighted head");
        assert_eq!(bytes, message.length());
        assert!(matches!(entry, MessageState::Published(Message::Inline(_))));
        self.positions
            .replace(key, MessageState::Published(message));
    }

    pub(super) fn claim(&mut self, key: Key<QueueId>, claim: Claim) {
        assert_eq!(self.front(key.scope()), Some(key));
        let MessageState::Published(message) = *self.entry(key).expect("preflighted head") else {
            unreachable!("preflighted published head");
        };
        self.positions
            .replace(key, MessageState::Claimed(message, claim));
    }

    pub(super) fn restore_claim(&mut self, key: Key<QueueId>, request: PullKey) {
        assert_eq!(self.front(key.scope()), Some(key));
        let MessageState::Claimed(message, claim) = *self.entry(key).expect("original claim")
        else {
            unreachable!("preflighted claim");
        };
        assert!(request == claim.request);
        self.positions
            .replace(key, MessageState::Published(message));
    }

    pub(super) fn deliver_claim(&mut self, key: Key<QueueId>, request: PullKey, length: usize) {
        assert_eq!(self.front(key.scope()), Some(key));
        assert!(matches!(
            self.entry(key).expect("original claim"),
            MessageState::Claimed(message, claim)
                if request == claim.request && length == message.length()
        ));
        self.remove(key);
    }

    fn remove(&mut self, key: Key<QueueId>) {
        self.bytes -= self.positions.remove(key);
    }

    pub(super) fn check_observer(&self, owner: usize) -> Result<(), Error> {
        if self
            .observers
            .as_ref()
            .is_some_and(|observers| observers.owner != owner)
        {
            return Err(Error::Busy);
        }
        Ok(())
    }

    pub(super) fn retain_observer(&mut self, owner: usize) {
        match &mut self.observers {
            Some(observers) => {
                assert_eq!(observers.owner, owner);
                observers.retained = observers
                    .retained
                    .checked_add(1)
                    .expect("bounded observer positions");
            }
            vacant @ None => {
                *vacant = Some(Observers {
                    owner,
                    retained: NonZeroUsize::MIN,
                });
            }
        }
    }

    pub(super) fn release_observer(&mut self, owner: usize) {
        let observers = self.observers.as_mut().expect("original observations");
        assert_eq!(observers.owner, owner);
        match NonZeroUsize::new(observers.retained.get() - 1) {
            Some(retained) => observers.retained = retained,
            None => self.observers = None,
        }
    }
}
