//! Queue admission, message transitions and logical capacity ownership.

pub(in crate::basis::copy) mod authority;
pub(super) mod claim;
mod entries;
mod grants;
mod index;
pub(in crate::basis::copy) mod observation;
mod retirement;

pub use grants::QueueGrants;
pub use retirement::CloseProgress;
pub(crate) use retirement::CloseStep;

use core::{num::NonZeroUsize, ptr};

use crate::{
    basis::pend::{HoldingAccess, WeakGrant},
    utils::{
        identity::treaty::{Generation, Slot},
        index::slots,
        sync::treaty::{TurnAccess, TurnAcquireError, TurnLock, TurnMode},
    },
};

use super::{Error, MessageId, Payload, Permit, PullKey, Rights, message::Message};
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
    Living(Limits),
    Retiring,
}

struct Observers {
    owner: usize,
    retained: NonZeroUsize,
}

pub(super) struct State<const N: usize> {
    phase: Phase,
    positions: Positions<N>,
    grants: slots::Slots<WeakGrant<Permit>, 4>,
    grant_scan: usize,
    grant_count: usize,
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
    pub(crate) fn plan<'a>(&'a self, plan: &mut crate::utils::sync::treaty::TurnPlan<'a, '_>) {
        plan.insert(&self.0).expect("original Copy queue");
    }

    pub const fn new() -> Self {
        Self::with_index(slots::Slots::embedded())
    }

    pub const fn with_grants<const G: usize>(storage: &'static mut QueueGrants<G>) -> Self {
        Self::with_index(slots::Slots::new(&mut storage.0))
    }

    const fn with_index(grants: slots::Slots<WeakGrant<Permit>, 4>) -> Self {
        Self(TurnLock::new(State {
            phase: Phase::Vacant { previous: None },
            positions: Positions::new(),
            grants,
            grant_scan: 0,
            grant_count: 0,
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
            } else {
                // Explicit Delete can leave old weak locators after retirement.
                state.grants.clear();
            }
            state.grant_scan = 0;
            state.grant_count = 0;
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
            } => self.grants.vacant().map(|_| ()).ok_or(Error::Capacity),
            Phase::Occupied {
                lifecycle: Lifecycle::Retiring,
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
        assert_eq!(self.grant_count, 0);
        self.record_grant(holding);
        self.phase = Phase::Occupied {
            generation,
            lifecycle: Lifecycle::Living(limits),
        };
    }

    pub(super) fn check_grant_capacity(&self) -> Result<(), Error> {
        self.open()?;
        self.grants.vacant().map(|_| ()).ok_or(Error::Capacity)
    }

    pub(super) fn track_grant(&mut self, holding: HoldingAccess<Permit>) {
        assert!(self.open().is_ok());
        self.record_grant(holding);
    }

    pub(super) fn open(&self) -> Result<Limits, Error> {
        match self.phase {
            Phase::Occupied {
                lifecycle: Lifecycle::Living(limits),
                ..
            } => Ok(limits),
            Phase::Occupied {
                lifecycle: Lifecycle::Private(_),
                ..
            } => Err(Error::Scope),
            Phase::Occupied {
                lifecycle: Lifecycle::Retiring,
                ..
            } => Err(Error::Shutting),
            Phase::Vacant { .. } | Phase::Retired => Err(Error::Gone),
        }
    }

    pub(super) fn closing(&self) -> bool {
        matches!(
            self.phase,
            Phase::Occupied {
                lifecycle: Lifecycle::Retiring,
                ..
            }
        )
    }

    fn close(&mut self) {
        match self.phase {
            Phase::Occupied { generation, .. } => {
                self.phase = Phase::Occupied {
                    generation,
                    lifecycle: Lifecycle::Retiring,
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
            lifecycle: Lifecycle::Retiring,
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
