//! One authorized condition per routed Wait. Only the source owns readiness.
use crate::{
    basis::{
        cage::{BindingRef, CageLocator, LocalHandle},
        copy::{CopyWaits, Permit, Queue, QueueId, Rights},
        pend::{self, HoldingAccess, PreparedUse, Registration, UseTarget},
        sign::{
            LocalTable, Member, RegistrationId, SignPermit, SignRights, Tick, WaitError,
            WaitOutcome,
        },
    },
    units::request::{DispatchError, Rejection, reject_cage, reject_pend},
    utils::sync::treaty::{TurnAccess, TurnPlan},
};

pub(super) enum Source<const N: usize, const W: usize> {
    Tick(&'static Tick<N>),
    Pull(&'static Queue<N>, QueueId, &'static CopyWaits<W>),
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Observer {
    Listener(HoldingAccess<SignPermit>),
    Consumer(HoldingAccess<Permit>),
}

impl Observer {
    pub(super) fn plan(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), pend::Error> {
        match self {
            Self::Listener(h) => h.plan(plan),
            Self::Consumer(h) => h.plan(plan),
        }
    }
    pub(super) fn prepare_use(
        self,
        held: &mut TurnAccess<'_>,
        target: UseTarget,
    ) -> Result<PreparedUse, pend::Error> {
        match self {
            Self::Listener(h) => h.prepare_use(held, target),
            Self::Consumer(h) => h.prepare_use(held, target),
        }
    }
}

impl<const N: usize, const W: usize> Source<N, W> {
    pub(super) fn plan(&self, plan: &mut TurnPlan<'_, '_>) {
        match self {
            Self::Tick(tick) => tick.plan(plan),
            Self::Pull(queue, _, waits) => {
                queue.plan(plan);
                waits.plan(plan);
            }
        }
    }
    pub(super) fn observer(
        &self,
        held: &mut TurnAccess<'_>,
        cage: CageLocator,
        word: LocalHandle,
        proof: BindingRef,
    ) -> Result<Observer, Rejection> {
        match self {
            Self::Tick(_) => cage
                .holding(held, word, Some(proof))
                .map(Observer::Listener),
            Self::Pull(..) => cage
                .holding(held, word, Some(proof))
                .map(Observer::Consumer),
        }
        .map_err(reject_cage)
    }
    pub(super) fn authorize(
        &self,
        held: &mut TurnAccess<'_>,
        observer: Observer,
    ) -> Result<(), Rejection> {
        match (self, observer) {
            (Self::Tick(tick), Observer::Listener(h)) => {
                tick.authorize_held(held, h, Some(SignRights::LISTEN))
                    .map_err(|_| Rejection::Denied)?;
            }
            (Self::Pull(_, id, _), Observer::Consumer(h)) => h
                .resolve(held)
                .map_err(reject_pend)?
                .check(*id, Rights::PULL)
                .map_err(|_| Rejection::Denied)?,
            _ => return Err(Rejection::Denied),
        }
        Ok(())
    }
    pub(super) fn condition(
        &self,
        held: &mut TurnAccess<'_>,
    ) -> Result<Option<WaitOutcome>, DispatchError> {
        match self {
            Self::Tick(tick) => tick
                .condition_held(held)
                .map_err(|e| DispatchError::Sign(e.into())),
            Self::Pull(queue, id, waits) => queue
                .observation(held, *id, waits.owner())
                .map_err(|_| DispatchError::WaitState),
        }
    }
    pub(super) fn reserve(
        &self,
        held: &mut TurnAccess<'_>,
        member: Member,
    ) -> Result<RegistrationId, WaitError> {
        match self {
            Self::Tick(tick) => tick.reserve_observation(held, member),
            Self::Pull(queue, id, waits) => {
                queue
                    .check_observation(held, *id, waits.owner())
                    .map_err(|_| WaitError::Gone)?;
                let link = waits.reserve(held, *id, member)?;
                queue.retain_observation(held, *id, waits.owner());
                Ok(link)
            }
        }
    }
    pub(super) fn local<'a>(&'a self, held: &'a mut TurnAccess<'_>) -> &'a mut dyn LocalTable {
        match self {
            Self::Tick(tick) => tick.observation_table(held),
            Self::Pull(_, _, waits) => waits.local(held),
        }
    }
    pub(super) fn release(&self, held: &mut TurnAccess<'_>) {
        if let Self::Pull(queue, id, waits) = self {
            queue.release_observation(held, *id, waits.owner())
        }
    }
    pub(super) fn locate(
        &self,
        link: RegistrationId,
        member: Member,
    ) -> Result<Registration, DispatchError> {
        let grant = match self {
            Self::Tick(tick) => {
                tick.service_grants(link, member, 1)
                    .map_err(DispatchError::Sign)?;
                tick.locate_observation(link, member)??
            }
            Self::Pull(queue, id, waits) => {
                queue
                    .collect_grants(*id, 1)
                    .map_err(|_| DispatchError::WaitState)?;
                waits.locate(link, member)??
            }
        };
        grant.ok_or(DispatchError::WaitState)
    }
}
