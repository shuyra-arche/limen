//! A queue's private lifecycle owner stays in the publishing Cage while
//! external positions hold scoped PUSH, PULL, PEEK or DELETE rights.
use super::{Error, Permit, Queue, QueueId, QueueOwner, Rights};
use crate::{
    basis::{
        cage::{self, Directory, ObjectSlot, Published},
        pend::{BranchRevoker, DirectSlot, HoldingAccess},
    },
    metal::sync::treaty::{TurnMode, TurnWorkspace},
};

pub struct PublishedQueue<const N: usize, D: 'static> {
    queue: &'static Queue<N, D>,
    id: QueueId,
    object: Published<QueueOwner<N, D>>,
}

impl<const N: usize, D: Copy + Send> QueueOwner<N, D> {
    pub fn publish_in(
        self,
        destination: Directory<'_>,
        slot: &'static ObjectSlot<Self>,
        mode: TurnMode,
    ) -> Result<PublishedQueue<N, D>, (Self, Error)> {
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

impl<const N: usize, D: Copy + Send> PublishedQueue<N, D> {
    pub fn publication(&self) -> &Published<QueueOwner<N, D>> {
        &self.object
    }

    pub fn id(&self) -> QueueId {
        self.id
    }

    pub fn issue(
        &self,
        rights: Rights,
        target: &'static DirectSlot<Permit>,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<Permit>, BranchRevoker), Error> {
        let origin = self.object.origin();
        let mut work = TurnWorkspace::<4>::new();
        let mut plan = work.plan();
        self.queue.plan(&mut plan);
        origin.plan(&mut plan);
        target.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            self.queue.locked(held, self.id)?.open()?;
            Ok(origin.issue(
                held,
                target,
                Permit {
                    queue: self.id,
                    rights,
                },
            )?)
        })?
    }
}
