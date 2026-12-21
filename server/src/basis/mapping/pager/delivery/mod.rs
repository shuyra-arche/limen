//! Prepaid delivery and exact route ownership for synchronous fault notices.

use crate::basis::{
    cage::{self, Directory, ObjectSlot, Published},
    mapping::SpanId,
    pend::{BranchRevoker, HOLDING_PINS, HOLDING_TURNS, HoldingAccess, RootSupply},
};
use crate::utils::{
    identity::treaty::{LocalPosition, Outcome},
    sync::treaty::{TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};
use core::num::NonZeroU64;
use metal::processor::treaty::PageFaultCause;

pub(in crate::basis) struct IssueSeal(());

pub(in crate::basis::mapping) mod route;

pub use super::fault::FaultNotice;

impl FaultNotice {
    /// Fixed little-endian CPU fault description. The sequence resolves to the
    /// retained typed identities at the receiving queue. Reserved bytes are zero.
    pub(crate) fn descriptor(&self, serial: u64) -> [u8; 40] {
        let mut bytes = [0; 40];
        bytes[0] = 1;
        bytes[1] = match self.cause {
            PageFaultCause::Instruction => 12,
            PageFaultCause::Load => 13,
            PageFaultCause::Store => 15,
        };
        bytes[8..16].copy_from_slice(&serial.to_le_bytes());
        bytes[16..24].copy_from_slice(&self.pc.get().to_le_bytes());
        bytes[24..32].copy_from_slice(&self.target().address.get().to_le_bytes());
        bytes[32..].copy_from_slice(&self.deadline.to_le_bytes());
        bytes
    }
}

use crate::{basis::pend, utils::sync::treaty::TurnAcquireError};
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Cage(crate::basis::cage::Error),
    Acquire(TurnAcquireError),
    Pend(pend::Error),
    Shut,
    Scope,
    Capacity,
    Busy,
    Gone,
    Exhausted,
}
impl From<crate::basis::cage::Error> for Error {
    fn from(error: crate::basis::cage::Error) -> Self {
        Self::Cage(error)
    }
}
impl From<TurnAcquireError> for Error {
    fn from(e: TurnAcquireError) -> Self {
        Self::Acquire(e)
    }
}

/// A Queue never reopens. The original endpoint and its direction fix
/// the permit. Only a live holding can use it under the joint Turn.
#[derive(Clone, Copy)]
pub struct Permit<const PUSH: bool> {
    queue: &'static Queue,
}

pub type Push = Permit<true>;
pub type Pull = Permit<false>;

/// At most one head is claimed. The queue never reissues a generation,
/// even when the same notice is released and claimed again.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Claim {
    queue: usize,
    generation: NonZeroU64,
}

pub struct Storage<const M: usize, const R: usize> {
    messages: [Option<FaultNotice>; M],
    // The Bond owns the PUSH edge. This queue cannot reopen after
    // closure, so no replacement can return to a discovered position.
    routes: [Option<SpanId>; R],
}
impl<const M: usize, const R: usize> Storage<M, R> {
    pub const fn new() -> Self {
        Self {
            messages: [None; M],
            routes: [const { None }; R],
        }
    }
}
impl<const M: usize, const R: usize> Default for Storage<M, R> {
    fn default() -> Self {
        Self::new()
    }
}

struct State {
    // Construction prepays one publication. Ready admits new work.
    // After closure the admission position stays vacant forever, even
    // if old claims, routes or messages still need settlement.
    publication: Outcome<(), ()>,
    // Open admits an append or a receive of the head only. The retained
    // serials are exactly (received, published]. Shut may punch holes
    // but can never append or issue another claim.
    published: u64,
    received: u64,
    claim: LocalPosition<bool, (), Option<NonZeroU64>>,
    messages: &'static mut [Option<FaultNotice>],
    routes: &'static mut [Option<SpanId>],
}
pub struct Queue(TurnLock<State>);
/// The unique split transfers two independent obligations. Neither is
/// a permit, and neither may be copied or recovered from a Queue address.
pub struct Custody<const CLOSER: bool> {
    queue: &'static Queue,
}

/// Unique original shared-publication custody.
pub type Owner = Custody<false>;
/// Prepaid closure and settlement, even after publication returns.
pub type Close = Custody<true>;

// Push and Pull are founded by the same private queue issuer.
pub type PublishedQueue = cage::Issuer<Published<Owner>, Push, &'static Queue>;

impl State {
    fn index(&self, preceding: u64) -> usize {
        (preceding % self.messages.len() as u64) as usize
    }

    fn tail(&self) -> Result<usize, Error> {
        if self.publication.ready().is_none() {
            return Err(Error::Shut);
        }
        if self.published == u64::MAX {
            return Err(Error::Exhausted);
        }
        let at = self.index(self.published);
        self.messages[at]
            .is_none()
            .then_some(at)
            .ok_or(Error::Capacity)
    }
}

impl Queue {
    pub fn new<const M: usize, const R: usize>(
        storage: &'static mut Storage<M, R>,
    ) -> Result<Self, Error> {
        if M == 0 || R == 0 {
            return Err(Error::Capacity);
        }
        Ok(Self(TurnLock::new(State {
            publication: Outcome::Pending(()),
            published: 0,
            received: 0,
            claim: LocalPosition {
                generation: None,
                audience: (),
                state: false,
            },
            messages: &mut storage.messages,
            routes: &mut storage.routes,
        })))
    }
    pub fn split(&'static mut self) -> (&'static Self, Owner, Close) {
        (&*self, Owner { queue: &*self }, Close { queue: &*self })
    }
    pub(super) fn plan(
        &'static self,
        plan: &mut TurnPlan<'_, '_>,
    ) -> Result<(), crate::basis::mapping::Error> {
        plan.insert(&self.0)
            .map(|_| ())
            .map_err(|_| crate::basis::mapping::Error::Capacity)
    }
    fn identity(&self) -> usize {
        core::ptr::from_ref(self).addr()
    }
    fn current_claim(&self, state: &State) -> Option<Claim> {
        state.claim.state.then(|| Claim {
            queue: self.identity(),
            generation: state.claim.generation.expect("retained claim"),
        })
    }

    fn claimed_position(&self, state: &State, claim: Claim) -> Result<usize, Error> {
        if self.current_claim(state) != Some(claim) {
            return Err(Error::Gone);
        }
        Ok(state.index(state.received))
    }

    pub fn claim(
        &self,
        permit: HoldingAccess<Pull>,
        mode: TurnMode,
    ) -> Result<Option<(Claim, FaultNotice)>, Error> {
        let mut work = TurnWorkspace::<{ 1 + HOLDING_TURNS }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        plan.insert(&self.0).expect("original fault queue");
        permit.plan(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            if !core::ptr::eq(permit.resolve(held).map_err(Error::Pend)?.queue, self) {
                return Err(Error::Scope);
            }
            let state = held.access(&self.0).expect("original fault queue");
            if state.publication.ready().is_none() {
                return Err(Error::Shut);
            }
            if state.claim.state {
                return Err(Error::Busy);
            }
            let Some(head) = state.messages[state.index(state.received)] else {
                return Ok(None);
            };
            let next = state.claim.next_generation().ok_or(Error::Exhausted)?;
            state.claim.advance(next, true);
            Ok(Some((self.current_claim(state).expect("new claim"), head)))
        })?
    }

    /// The exact original claim survives closure of admission.
    pub fn descriptor(&self, claim: Claim) -> Result<[u8; 40], Error> {
        self.0.acquire(|state| {
            let at = self.claimed_position(state, claim)?;
            let notice = state.messages[at].as_ref().expect("retained head");
            Ok(notice.descriptor(state.received + 1))
        })?
    }

    pub fn receive(&self, claim: Claim) -> Result<FaultNotice, Error> {
        self.0.acquire(|state| {
            let at = self.claimed_position(state, claim)?;
            state.claim.state = false;
            state.received += 1;
            Ok(state.messages[at].take().expect("retained head"))
        })?
    }

    pub fn release_claim(&self, claim: Claim) -> Result<(), Error> {
        self.0.acquire(|state| {
            self.claimed_position(state, claim)?;
            state.claim.state = false;
            Ok(())
        })?
    }
}
impl Owner {
    pub fn publish_in(
        self,
        directory: Directory<'_>,
        slot: &'static ObjectSlot<Self>,
        mode: TurnMode,
    ) -> Result<PublishedQueue, (Self, Error)> {
        let queue = self.queue;
        let mut original = Some(self);
        let mut work = TurnWorkspace::<5>::new();
        let mut plan = work.plan();
        plan.insert(&queue.0).expect("original fault queue");
        slot.plan_publication(directory, &mut plan);
        plan.acquire(mode, |held| {
            let state = held.access(&queue.0).expect("original fault queue");
            if state.publication.is_vacant() {
                return Err(Error::Shut);
            }
            if state.publication.ready().is_some() {
                return Err(Error::Busy);
            }
            let object = slot.publish_with(directory, held, |_| {
                Ok::<_, cage::Error>(original.take().expect("private queue owner"))
            })?;
            held.access(&queue.0)
                .expect("original fault queue")
                .publication
                .resolve(());
            Ok(object.into_issuer(queue, IssueSeal(())))
        })
        .map_err(Error::from)
        .and_then(core::convert::identity)
        .map_err(|error| (original.expect("unpublished queue"), error))
    }

    /// Final custody settlement requires the independent closure owner to
    /// have drained the actual queue. No new authorization is necessary.
    pub fn settle(self) -> Result<(), (Self, Error)> {
        let result = self.queue.0.acquire(|state| {
            if !state.publication.is_vacant()
                || state.messages.iter().any(Option::is_some)
                || state.routes.iter().any(Option::is_some)
            {
                Err(Error::Busy)
            } else {
                Ok(())
            }
        });
        result
            .map_err(Error::from)
            .and_then(core::convert::identity)
            .map_err(|error| (self, error))
    }
}

impl PublishedQueue {
    pub fn issue_push(
        &self,
        supply: RootSupply<Push>,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<Push>, BranchRevoker), Error> {
        self.issue(supply, mode)
    }

    pub fn issue_pull(
        &self,
        supply: RootSupply<Pull>,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<Pull>, BranchRevoker), Error> {
        self.issue(supply, mode)
    }

    fn issue<const PUSH: bool>(
        &self,
        supply: RootSupply<Permit<PUSH>>,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<Permit<PUSH>>, BranchRevoker), Error>
    where
        IssueSeal: crate::basis::qualification::Issue<Permit<PUSH>>,
    {
        let queue = self.source(IssueSeal(()));
        let permit = Permit { queue };
        let origin = self.publication().origin();
        let mut work = TurnWorkspace::<4>::new();
        let mut plan = work.plan();
        plan.insert(&queue.0).expect("original queue");
        origin.plan(&mut plan);
        supply.plan(&mut plan);
        plan.acquire(mode, |held| {
            if held
                .access(&queue.0)
                .expect("original queue")
                .publication
                .ready()
                .is_none()
            {
                return Err(Error::Shut);
            }
            supply
                .issue(held, origin, permit, IssueSeal(()), |_, _| {})
                .map_err(Error::Pend)
        })?
    }
}

impl Close {
    /// An independent owner can rediscover an abandoned claim exactly.
    pub fn claim_at(&self, at: usize) -> Result<Option<Claim>, Error> {
        self.queue.0.acquire(|s| {
            s.messages.get(at).ok_or(Error::Capacity)?;
            Ok(self
                .queue
                .current_claim(s)
                .filter(|_| s.index(s.received) == at))
        })?
    }
    pub fn shut(&self) -> Result<(), Error> {
        self.queue.0.acquire(|s| s.publication = Outcome::Vacant)?;
        Ok(())
    }
    pub fn drain_at(&self, at: usize) -> Result<Option<FaultNotice>, Error> {
        self.queue.0.acquire(|s| {
            if !s.publication.is_vacant() {
                return Err(Error::Busy);
            }
            let notice = s.messages.get_mut(at).ok_or(Error::Capacity)?.take();
            if s.index(s.received) == at {
                s.claim.state = false;
            }
            Ok(notice)
        })?
    }
}

#[cfg(test)]
#[path = "../../../../../tests/basis/mapping/pager/delivery_publication.rs"]
mod tests;

native_fixture! {
    #[path = "../../../../../tests/basis/mapping/pager/delivery.rs"]
    pub mod verification;
}
