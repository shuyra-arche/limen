//! Prepaid, fixed-record Copy delivery for synchronous CPU faults.
use crate::basis::{
    nest::{FaultNotice, RouteUse},
    pend::{self, BranchRevoker, DirectSlot, HOLDING_TURNS, HoldingAccess},
};
use crate::metal::sync::treaty::{TurnAccess, TurnAcquireError, TurnLock, TurnMode, TurnWorkspace};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquire(TurnAcquireError),
    Pend(pend::Error),
    Shut,
    Scope,
    Capacity,
    Busy,
    Gone,
    Exhausted,
}
impl From<TurnAcquireError> for Error {
    fn from(e: TurnAcquireError) -> Self {
        Self::Acquire(e)
    }
}

#[derive(Clone, Copy)]
pub struct Push {
    pub(crate) queue: &'static FaultCopy,
}
#[derive(Clone, Copy)]
pub struct Pull {
    queue: &'static FaultCopy,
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
    id: MessageId,
    notice: FaultNotice,
    claimed: Option<Claim>,
}

pub struct Storage<const M: usize, const R: usize> {
    messages: [Option<Message>; M],
    routes: [Option<RouteUse>; R],
}
impl<const M: usize, const R: usize> Storage<M, R> {
    pub const fn new() -> Self {
        Self {
            messages: [None; M],
            routes: [None; R],
        }
    }
}
impl<const M: usize, const R: usize> Default for Storage<M, R> {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) struct State {
    pub open: bool,
    next_message: u64,
    next_claim: u64,
    messages: &'static mut [Option<Message>],
    pub routes: &'static mut [Option<RouteUse>],
}
pub struct FaultCopy(pub(crate) TurnLock<State>);
pub struct Owner {
    pub(crate) queue: &'static FaultCopy,
}

impl FaultCopy {
    pub fn new<const M: usize, const R: usize>(
        storage: &'static mut Storage<M, R>,
    ) -> Result<Self, Error> {
        if M == 0 || R == 0 {
            return Err(Error::Capacity);
        }
        Ok(Self(TurnLock::new(State {
            open: true,
            next_message: 0,
            next_claim: 0,
            messages: &mut storage.messages,
            routes: &mut storage.routes,
        })))
    }
    pub fn split(&'static mut self) -> (&'static Self, Owner) {
        (&*self, Owner { queue: &*self })
    }
    fn identity(&self) -> usize {
        core::ptr::from_ref(self).addr()
    }
    pub(crate) fn preflight(&self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let state = held.access(&self.0).ok_or(Error::Scope)?;
        if !state.open {
            return Err(Error::Shut);
        }
        if state.next_message == u64::MAX {
            return Err(Error::Exhausted);
        }
        if state.messages.iter().all(Option::is_some) {
            return Err(Error::Capacity);
        }
        Ok(())
    }
    /// Called only by the original checked CPU request producer under the same Turn.
    pub(crate) fn publish(&self, held: &mut TurnAccess<'_>, notice: FaultNotice) -> MessageId {
        let state = held.access(&self.0).expect("original Copy queue");
        state.next_message += 1;
        let id = MessageId {
            queue: self.identity(),
            serial: state.next_message,
        };
        *state
            .messages
            .iter_mut()
            .find(|m| m.is_none())
            .expect("prepaid message") = Some(Message {
            id,
            notice,
            claimed: None,
        });
        id
    }

    pub fn claim(
        &self,
        permit: HoldingAccess<Pull>,
        mode: TurnMode,
    ) -> Result<Option<(Claim, FaultNotice)>, Error> {
        let mut work = TurnWorkspace::<{ 1 + HOLDING_TURNS }>::new();
        let mut plan = work.plan();
        plan.insert(&self.0).expect("original Copy");
        permit.plan(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            if !core::ptr::eq(permit.resolve(held).map_err(Error::Pend)?.queue, self) {
                return Err(Error::Scope);
            }
            let state = held.access(&self.0).expect("original Copy");
            if !state.open {
                return Err(Error::Shut);
            }
            let Some(head) = state
                .messages
                .iter_mut()
                .flatten()
                .min_by_key(|m| m.id.serial)
            else {
                return Ok(None);
            };
            if head.claimed.is_some() {
                return Err(Error::Busy);
            }
            state.next_claim = state.next_claim.checked_add(1).ok_or(Error::Exhausted)?;
            let claim = Claim {
                message: head.id,
                generation: state.next_claim,
            };
            head.claimed = Some(claim);
            Ok(Some((claim, head.notice)))
        })?
    }

    /// Settle the same linear claim, even if admission to new work has closed.
    pub fn descriptor(&self, claim: Claim) -> Result<[u8; 40], Error> {
        self.0.acquire(|s| {
            s.messages
                .iter()
                .flatten()
                .find(|m| m.claimed == Some(claim))
                .map(|m| m.notice.descriptor(m.id.serial))
                .ok_or(Error::Gone)
        })?
    }

    pub fn receive(&self, claim: Claim) -> Result<FaultNotice, Error> {
        self.0.acquire(|s| {
            let slot = s
                .messages
                .iter_mut()
                .find(|v| v.as_ref().is_some_and(|m| m.claimed == Some(claim)))
                .ok_or(Error::Gone)?;
            Ok(slot.take().expect("original claim").notice)
        })?
    }
    pub fn release_claim(&self, claim: Claim) -> Result<(), Error> {
        self.0.acquire(|s| {
            let m = s
                .messages
                .iter_mut()
                .flatten()
                .find(|m| m.claimed == Some(claim))
                .ok_or(Error::Gone)?;
            m.claimed = None;
            Ok(())
        })?
    }
}
impl Owner {
    pub fn issue_push(
        &self,
        receiver: &'static DirectSlot<Push>,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<Push>, BranchRevoker), Error> {
        self.issue(receiver, Push { queue: self.queue }, mode)
    }
    pub fn issue_pull(
        &self,
        receiver: &'static DirectSlot<Pull>,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<Pull>, BranchRevoker), Error> {
        self.issue(receiver, Pull { queue: self.queue }, mode)
    }
    fn issue<P: Copy + Send + 'static>(
        &self,
        receiver: &'static DirectSlot<P>,
        permit: P,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<P>, BranchRevoker), Error> {
        let mut work = TurnWorkspace::<3>::new();
        let mut plan = work.plan();
        plan.insert(&self.queue.0).expect("original queue");
        receiver.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            if !held.access(&self.queue.0).expect("original queue").open {
                return Err(Error::Shut);
            }
            receiver.publish(held, permit).map_err(Error::Pend)
        })?
    }
    /// An independent owner can rediscover an abandoned claim exactly.
    pub fn claim_at(&self, at: usize) -> Result<Option<Claim>, Error> {
        self.queue.0.acquire(|s| {
            Ok(s.messages
                .get(at)
                .ok_or(Error::Capacity)?
                .and_then(|m| m.claimed))
        })?
    }
    pub fn shut(&self) -> Result<(), Error> {
        self.queue.0.acquire(|s| s.open = false)?;
        Ok(())
    }
    pub fn drain_at(&self, at: usize) -> Result<Option<FaultNotice>, Error> {
        self.queue.0.acquire(|s| {
            if s.open {
                return Err(Error::Busy);
            }
            Ok(s.messages
                .get_mut(at)
                .ok_or(Error::Capacity)?
                .take()
                .map(|m| m.notice))
        })?
    }
}
