//! Queue readiness and retained observation supply keep their native capacities.

use crate::{
    basis::{
        copy::{CopyWaits, QueueId},
        pend::Registration,
        sign::{LocalTable, Member, RegistrationId, WaitOutcome},
    },
    cross::copy::Queue,
    metal::sync::treaty::{TurnAccess, TurnPlan},
};

use super::{CopyInterest, Error};

/// A resident Copy queue supplied as a wait source.
#[expect(
    private_bounds,
    reason = "queue observation operates under the native queue Turn"
)]
pub trait QueueSource: NativeQueue {}

impl<const N: usize> QueueSource for Queue<N> {}

pub(super) trait NativeQueue: Sync {
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>);
    fn condition(
        &self,
        held: &mut TurnAccess<'_>,
        id: QueueId,
        owner: usize,
        interest: CopyInterest,
    ) -> Result<Option<WaitOutcome>, Error>;
    fn check(&self, held: &mut TurnAccess<'_>, id: QueueId, owner: usize) -> Result<(), Error>;
    fn retain(&self, held: &mut TurnAccess<'_>, id: QueueId, owner: usize);
    fn release(&self, held: &mut TurnAccess<'_>, id: QueueId, owner: usize);
}

impl<const N: usize> NativeQueue for Queue<N> {
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        self.plan_observation(plan);
    }

    fn condition(
        &self,
        held: &mut TurnAccess<'_>,
        id: QueueId,
        owner: usize,
        interest: CopyInterest,
    ) -> Result<Option<WaitOutcome>, Error> {
        Ok(match interest {
            CopyInterest::Pull => self.observation(held, id, owner)?,
            CopyInterest::Push(length) => self.push_observation(held, id, owner, length)?,
        })
    }

    fn check(&self, held: &mut TurnAccess<'_>, id: QueueId, owner: usize) -> Result<(), Error> {
        Ok(self.check_observation(held, id, owner)?)
    }

    fn retain(&self, held: &mut TurnAccess<'_>, id: QueueId, owner: usize) {
        self.retain_observation(held, id, owner);
    }

    fn release(&self, held: &mut TurnAccess<'_>, id: QueueId, owner: usize) {
        self.release_observation(held, id, owner);
    }
}

/// Original Copy registration storage supplied alongside a queue.
#[expect(
    private_bounds,
    reason = "only Copy may publish or retire a native position"
)]
pub trait QueueRegistrations: NativeWaits {}

impl<const W: usize> QueueRegistrations for CopyWaits<W> {}

pub(super) trait NativeWaits: Sync {
    fn owner(&self) -> usize;
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>);
    fn reserve(
        &self,
        held: &mut TurnAccess<'_>,
        id: QueueId,
        member: Member,
    ) -> Result<RegistrationId, Error>;
    fn local<'a>(&'a self, held: &'a mut TurnAccess<'_>) -> &'a mut dyn LocalTable;
    fn locate(&self, local: RegistrationId, member: Member) -> Result<Option<Registration>, Error>;
}

impl<const W: usize> NativeWaits for CopyWaits<W> {
    fn owner(&self) -> usize {
        self.owner()
    }

    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        plan.insert(&self.links).expect("Copy observation owner");
    }

    fn reserve(
        &self,
        held: &mut TurnAccess<'_>,
        id: QueueId,
        member: Member,
    ) -> Result<RegistrationId, Error> {
        Ok(held
            .access(&self.links)
            .expect("Copy observation owner")
            .reserve(self.identity(id), member)?)
    }

    fn local<'a>(&'a self, held: &'a mut TurnAccess<'_>) -> &'a mut dyn LocalTable {
        held.access(&self.links).expect("Copy observation owner")
    }

    fn locate(&self, local: RegistrationId, member: Member) -> Result<Option<Registration>, Error> {
        Ok(self
            .links
            .acquire(|table| table.linked_grant(local, member))??)
    }
}
