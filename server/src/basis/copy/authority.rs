//! A queue's private lifecycle owner stays in the publishing Cage while
//! external positions hold scoped PUSH, PULL, PEEK or DELETE rights.

use super::{Error, Queue, QueueId, QueueOwner, queue::State};
use crate::{
    basis::{
        cage::{self, Directory, ObjectSlot, Published},
        pend::{BranchRevoker, HOLDING_PINS, HOLDING_TURNS, HoldingAccess, RootSupply},
    },
    metal::sync::treaty::{TurnMode, TurnWorkspace},
};

pub struct PublishedQueue<const N: usize> {
    queue: &'static Queue<N>,
    id: QueueId,
    object: Published<QueueOwner<N>>,
}

impl<const N: usize> QueueOwner<N> {
    pub fn publish_in(
        self,
        destination: Directory<'_>,
        slot: &'static ObjectSlot<Self>,
        mode: TurnMode,
    ) -> Result<PublishedQueue<N>, (Self, Error)> {
        let queue = self.queue;
        let id = self.id;
        let mut owner = Some(self);
        let mut work = TurnWorkspace::<5>::new();
        let mut plan = work.plan();
        queue.plan(&mut plan);
        slot.plan_publication(destination, &mut plan);
        let result = plan.acquire(mode, |held| {
            queue.locked(held, id)?.open()?;
            let object = slot.publish_with(destination, held, |_| {
                Ok::<_, cage::Error>(owner.take().expect("private queue"))
            })?;
            Ok(PublishedQueue { queue, id, object })
        });
        result
            .map_err(Error::from)
            .and_then(core::convert::identity)
            .map_err(|error| (owner.expect("unpublished queue"), error))
    }
}

impl<const N: usize> PublishedQueue<N> {
    pub fn publication(&self) -> &Published<QueueOwner<N>> {
        &self.object
    }

    pub fn id(&self) -> QueueId {
        self.id
    }

    pub fn issue(
        &self,
        rights: Rights,
        supply: RootSupply<Permit>,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<Permit>, BranchRevoker), Error> {
        let origin = self.object.origin();
        let mut work = TurnWorkspace::<4>::new();
        let mut plan = work.plan();
        self.queue.plan(&mut plan);
        origin.plan(&mut plan);
        supply.plan(&mut plan);
        plan.acquire(mode, |held| {
            self.queue.locked(held, self.id)?.open()?;
            Ok(supply.issue(
                held,
                origin,
                Permit {
                    queue: self.id,
                    rights,
                },
            )?)
        })?
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rights(u8);

impl Rights {
    pub const PUSH: Self = Self(1);
    pub const PULL: Self = Self(2);
    pub const PEEK: Self = Self(4);
    pub const DELETE: Self = Self(8);
    pub const ALL: Self = Self(15);

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn contains(self, right: Self) -> bool {
        self.covers(right)
    }

    pub const fn covers(self, required: Self) -> bool {
        self.0 & required.0 == required.0
    }
}

#[derive(Clone, Copy)]
pub struct Permit {
    queue: QueueId,
    rights: Rights,
}

impl Permit {
    pub(crate) fn check(self, queue: QueueId, right: Rights) -> Result<(), Error> {
        if self.queue != queue || !self.rights.contains(right) {
            return Err(Error::Scope);
        }
        Ok(())
    }
}

impl<const N: usize> Queue<N> {
    pub(super) fn with_right<R>(
        &self,
        id: QueueId,
        permit: HoldingAccess<Permit>,
        right: Rights,
        mode: TurnMode,
        apply: impl FnOnce(&mut State<N>) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let mut work = TurnWorkspace::<{ 1 + HOLDING_TURNS }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        self.plan(&mut plan);
        permit.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            permit.resolve(held)?.check(id, right)?;
            apply(self.locked(held, id)?)
        })?
    }
}
