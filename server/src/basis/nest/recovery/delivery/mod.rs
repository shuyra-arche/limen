//! Prepaid delivery and exact route ownership for synchronous fault notices.

use super::{RecoveryAddress, RecoveryAttempt};
use crate::basis::{
    cage::{self, Directory, ObjectSlot, Published},
    pend::{BranchRevoker, HOLDING_PINS, HOLDING_TURNS, HoldingAccess, RootSupply},
};
use crate::utils::sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace};
use metal::model::InternalAddress;
use {crate::basis::room::Occupancy, metal::processor::treaty::PageFaultCause};

pub(in crate::basis) struct IssueSeal(());

pub(in crate::basis::nest) mod route;
use route::RouteUse;

/// A descriptor names an original request. The Pager uses its own Nest and
/// Flat holdings to act on it. No page-table or kernel object pointer is encoded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FaultNotice {
    pub attempt: RecoveryAttempt,
    pub target: RecoveryAddress,
    pub occupancy: Occupancy,
    pub pc: InternalAddress,
    pub cause: PageFaultCause,
    pub deadline: u64,
}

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
        bytes[24..32].copy_from_slice(&self.target.address.get().to_le_bytes());
        bytes[32..].copy_from_slice(&self.deadline.to_le_bytes());
        bytes
    }
}

pub use super::super::DeliveryError as Error;

#[derive(Clone, Copy)]
pub struct Push {
    queue: &'static Queue,
}
#[derive(Clone, Copy)]
pub struct Pull {
    queue: &'static Queue,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MessageId {
    queue: usize,
    serial: u64,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Claim {
    message: MessageId,
    generation: u64,
}
#[derive(Clone, Copy)]
struct Message {
    serial: u64,
    notice: FaultNotice,
}

pub struct Storage<const M: usize, const R: usize> {
    messages: [Option<Message>; M],
    routes: [Option<RouteUse>; R],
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

#[derive(Clone, Copy, Eq, PartialEq)]
enum QueuePhase {
    Private,
    Open,
    Shut,
}

struct State {
    phase: QueuePhase,
    next_message: u64,
    next_claim: u64,
    // Only the FIFO head can be claimed. No successor can be claimed
    // before this position is received or released.
    claimed: Option<usize>,
    messages: &'static mut [Option<Message>],
    routes: &'static mut [Option<RouteUse>],
}
pub struct Queue(TurnLock<State>);
/// Unique original shared-publication custody.
pub struct Owner {
    queue: &'static Queue,
}

/// Prepaid closure and settlement responsibility, independent of the
/// original shared authorization or any submitting/receiving holding.
pub struct Close {
    queue: &'static Queue,
}

pub struct PublishedQueue {
    queue: &'static Queue,
    object: Published<Owner>,
}

/// Selected under the same Turn as request publication or retry.
pub(super) struct Vacancy {
    queue: &'static Queue,
    at: usize,
}

impl Vacancy {
    pub(super) fn publish(self, held: &mut TurnAccess<'_>, notice: FaultNotice) {
        let state = held.access(&self.queue.0).expect("original fault queue");
        state.next_message += 1;
        let slot = &mut state.messages[self.at];
        assert!(slot.is_none(), "prepaid message");
        *slot = Some(Message {
            serial: state.next_message,
            notice,
        });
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
            phase: QueuePhase::Private,
            next_message: 0,
            next_claim: 0,
            claimed: None,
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
    ) -> Result<(), crate::basis::nest::Error> {
        plan.insert(&self.0)
            .map(|_| ())
            .map_err(|_| crate::basis::nest::Error::Capacity)
    }
    fn identity(&self) -> usize {
        core::ptr::from_ref(self).addr()
    }
    fn preflight(&'static self, held: &mut TurnAccess<'_>) -> Result<Vacancy, Error> {
        let state = held.access(&self.0).ok_or(Error::Scope)?;
        if state.phase != QueuePhase::Open {
            return Err(Error::Shut);
        }
        if state.next_message == u64::MAX {
            return Err(Error::Exhausted);
        }
        let at = state
            .messages
            .iter()
            .position(Option::is_none)
            .ok_or(Error::Capacity)?;
        Ok(Vacancy { queue: self, at })
    }

    fn current_claim(&self, state: &State) -> Option<(usize, Claim)> {
        let at = state.claimed?;
        let serial = state.messages[at].as_ref().expect("retained head").serial;
        Some((
            at,
            Claim {
                message: MessageId {
                    queue: self.identity(),
                    serial,
                },
                generation: state.next_claim,
            },
        ))
    }

    fn claimed_position(&self, state: &State, claim: Claim) -> Result<usize, Error> {
        self.current_claim(state)
            .filter(|(_, original)| *original == claim)
            .map(|(at, _)| at)
            .ok_or(Error::Gone)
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
            if state.phase != QueuePhase::Open {
                return Err(Error::Shut);
            }
            if state.claimed.is_some() {
                return Err(Error::Busy);
            }
            let Some((at, head)) = state
                .messages
                .iter()
                .enumerate()
                .filter_map(|(at, slot)| slot.as_ref().map(|m| (at, m)))
                .min_by_key(|(_, m)| m.serial)
            else {
                return Ok(None);
            };
            state.next_claim = state.next_claim.checked_add(1).ok_or(Error::Exhausted)?;
            state.claimed = Some(at);
            let (_, claim) = self.current_claim(state).expect("new claim");
            Ok(Some((claim, head.notice)))
        })?
    }

    /// The exact original claim survives closure of admission.
    pub fn descriptor(&self, claim: Claim) -> Result<[u8; 40], Error> {
        self.0.acquire(|state| {
            let at = self.claimed_position(state, claim)?;
            let m = state.messages[at].as_ref().expect("retained head");
            Ok(m.notice.descriptor(m.serial))
        })?
    }

    pub fn receive(&self, claim: Claim) -> Result<FaultNotice, Error> {
        self.0.acquire(|state| {
            let at = self.claimed_position(state, claim)?;
            state.claimed = None;
            Ok(state.messages[at].take().expect("retained head").notice)
        })?
    }

    pub fn release_claim(&self, claim: Claim) -> Result<(), Error> {
        self.0.acquire(|state| {
            self.claimed_position(state, claim)?;
            state.claimed = None;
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
            match held.access(&queue.0).expect("original fault queue").phase {
                QueuePhase::Private => {}
                QueuePhase::Open => return Err(Error::Busy),
                QueuePhase::Shut => return Err(Error::Shut),
            }
            let object = slot.publish_with(directory, held, |_| {
                Ok::<_, cage::Error>(original.take().expect("private queue owner"))
            })?;
            held.access(&queue.0).expect("original fault queue").phase = QueuePhase::Open;
            Ok(PublishedQueue { queue, object })
        })
        .map_err(Error::from)
        .and_then(core::convert::identity)
        .map_err(|error| (original.expect("unpublished queue"), error))
    }

    /// Final custody settlement requires the independent closure owner to
    /// have drained the actual queue. No new authorization is necessary.
    pub fn settle(self) -> Result<(), (Self, Error)> {
        let result = self.queue.0.acquire(|state| {
            if state.phase != QueuePhase::Shut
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
    pub fn publication(&self) -> &Published<Owner> {
        &self.object
    }

    pub fn issue_push(
        &self,
        supply: RootSupply<Push>,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<Push>, BranchRevoker), Error> {
        self.issue(supply, Push { queue: self.queue }, mode)
    }

    pub fn issue_pull(
        &self,
        supply: RootSupply<Pull>,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<Pull>, BranchRevoker), Error> {
        self.issue(supply, Pull { queue: self.queue }, mode)
    }

    fn issue<P: Copy + Send + Sync + 'static>(
        &self,
        supply: RootSupply<P>,
        permit: P,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<P>, BranchRevoker), Error>
    where
        IssueSeal: crate::basis::qualification::Issue<P>,
    {
        let origin = self.object.origin();
        let mut work = TurnWorkspace::<4>::new();
        let mut plan = work.plan();
        plan.insert(&self.queue.0).expect("original queue");
        origin.plan(&mut plan);
        supply.plan(&mut plan);
        plan.acquire(mode, |held| {
            if held.access(&self.queue.0).expect("original queue").phase != QueuePhase::Open {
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
                .filter(|(index, _)| *index == at)
                .map(|(_, claim)| claim))
        })?
    }
    pub fn shut(&self) -> Result<(), Error> {
        self.queue.0.acquire(|s| s.phase = QueuePhase::Shut)?;
        Ok(())
    }
    pub fn drain_at(&self, at: usize) -> Result<Option<FaultNotice>, Error> {
        self.queue.0.acquire(|s| {
            if s.phase != QueuePhase::Shut {
                return Err(Error::Busy);
            }
            let slot = s.messages.get_mut(at).ok_or(Error::Capacity)?;
            if s.claimed == Some(at) {
                s.claimed = None;
            }
            Ok(slot.take().map(|m| m.notice))
        })?
    }
}

#[cfg(test)]
#[path = "../../../../../tests/basis/nest/delivery_publication.rs"]
mod tests;
