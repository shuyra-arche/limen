//! A queue's private lifecycle owner stays in the publishing Cage while
//! external positions hold scoped PUSH, PULL, PEEK or DELETE rights.

/// Only the actual issuer may create an independent root.
pub(in crate::basis) struct IssueSeal(());
pub(in crate::basis) struct FoundingSeal(());

use crate::basis::copy::{Error, Queue, QueueId, QueueOwner, queue::State};
use crate::basis::pend::Derivation;
use crate::{
    basis::{
        cage::{Directory, ObjectSlot, Published},
        pend::{
            BranchRevoker, HOLDING_AUTHORITY_TURNS, HOLDING_PINS, HOLDING_TURNS, HoldingAccess,
            HoldingSlot, PendPool, RootSupply,
        },
    },
    utils::sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
};

/// Only this authority owner can construct a checked child admission.
pub(in crate::basis) struct DeriveSeal(());

pub type PublishedQueue<const N: usize> =
    crate::basis::cage::Issuer<Published<QueueOwner<N>>, Permit, super::Location<Queue<N>>>;

impl<const N: usize> QueueOwner<N> {
    pub fn publish_in(
        self,
        destination: Directory<'_>,
        slot: &'static ObjectSlot<Self>,
        rights: Rights,
        supply: RootSupply<Permit>,
        mode: TurnMode,
    ) -> Result<(PublishedQueue<N>, HoldingAccess<Permit>, BranchRevoker), (Self, Error)> {
        let location = self.0;
        let queue = location.storage;
        let id = self.id();
        let mut owner = Some(self);
        let mut work = TurnWorkspace::<7>::new();
        let mut plan = work.plan();
        queue.plan(&mut plan);
        slot.plan_publication(destination, &mut plan);
        supply.plan(&mut plan);
        let result = plan.acquire(mode, |held| {
            queue.locked(held, id)?.check_publication()?;
            supply.preflight(held)?;
            let (object, (holding, revoker)) = slot.publish_group(
                destination,
                held,
                1,
                |_, _| Ok::<_, Error>(owner.take().expect("private queue")),
                |held, group, _, owner| {
                    let result = group.install(held, supply, Permit { queue: id, rights });
                    queue
                        .locked(held, id)
                        .expect("preflighted queue")
                        .publish_first(result.0);
                    (owner, result)
                },
                FoundingSeal(()),
            )?;
            Ok((
                object.into_issuer(location, IssueSeal(())),
                holding,
                revoker,
            ))
        });
        result
            .map_err(Error::from)
            .and_then(core::convert::identity)
            .map_err(|error| (owner.expect("unpublished queue"), error))
    }
}

impl<const N: usize> PublishedQueue<N> {
    pub fn id(&self) -> QueueId {
        QueueId::original(self.source(IssueSeal(())))
    }

    /// Trusted management can found an independent root only while one
    /// exact installed external grant still authorizes this queue. A weak
    /// index entry or retained publisher alone cannot resurrect a queue.
    pub fn issue(
        &self,
        witness: HoldingAccess<Permit>,
        rights: Rights,
        supply: RootSupply<Permit>,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<Permit>, BranchRevoker), Error> {
        let location = self.source(IssueSeal(()));
        let queue = location.storage;
        let id = QueueId::original(location);
        let origin = self.publication().origin();
        let mut work = TurnWorkspace::<{ 4 + HOLDING_AUTHORITY_TURNS }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        queue.plan(&mut plan);
        origin.plan(&mut plan);
        supply.plan(&mut plan);
        witness.plan_authority(&mut plan)?;
        plan.acquire(mode, |held| {
            origin.check_distribution(held)?;
            witness.resolve(held)?.check_scope(id)?;
            queue.locked(held, id)?.check_grant_capacity()?;
            Ok(supply.issue(
                held,
                origin,
                Permit { queue: id, rights },
                IssueSeal(()),
                |held, holding| {
                    queue
                        .locked(held, id)
                        .expect("preflighted queue")
                        .track_grant(holding);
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Permit {
    queue: QueueId,
    rights: Rights,
}

impl Permit {
    pub(crate) fn only_pull(self) -> bool {
        self.rights == Rights::PULL
    }
    fn check_scope(self, queue: QueueId) -> Result<(), Error> {
        if self.queue != queue {
            return Err(Error::Scope);
        }
        Ok(())
    }

    pub(crate) fn check(self, queue: QueueId, right: Rights) -> Result<(), Error> {
        self.check_scope(queue)?;
        if !self.rights.covers(right) {
            return Err(Error::Rights);
        }
        Ok(())
    }
}

impl<const N: usize> Queue<N> {
    /// Validate the actual live holder and the resource's admission together.
    /// Share and Transfer preserve the already indexed branch identity.
    pub(crate) fn check_distribution(
        &self,
        held: &mut TurnAccess<'_>,
        source: HoldingAccess<Permit>,
    ) -> Result<(), Error> {
        let original = source.resolve(held)?;
        self.locked(held, original.queue)?.open()?;
        Ok(())
    }

    /// A new child is published only with its own prepaid discovery position.
    pub(crate) fn derive_held(
        &self,
        held: &mut TurnAccess<'_>,
        source: HoldingAccess<Permit>,
        pool: &'static PendPool<Permit>,
        receiver: &'static HoldingSlot<Permit>,
        rights: Rights,
    ) -> Result<(HoldingAccess<Permit>, BranchRevoker), Error> {
        let original = source.resolve(held)?;
        original.check(original.queue, rights)?;
        self.locked(held, original.queue)?.check_grant_capacity()?;
        let proof = Derivation::new(
            held,
            source,
            Permit {
                queue: original.queue,
                rights,
            },
            DeriveSeal(()),
            |held, holding| {
                self.locked(held, original.queue)
                    .expect("preflighted queue")
                    .track_grant(holding);
            },
        );
        Ok(proof.commit(pool, receiver)?)
    }

    pub(in crate::basis::copy) fn with_right<R>(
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
