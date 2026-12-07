//! Bounded original reservation discovery and closed-queue settlement.

use crate::{
    basis::pend::{HOLDING_PINS, HOLDING_TURNS},
    metal::sync::treaty::{TurnMode, TurnWorkspace},
};

use super::{Error, Message, MessageId, MessageState, PullKey, Queue, QueueId, QueueOwner};

impl<const N: usize> QueueOwner<N> {
    pub fn id(&self) -> QueueId {
        self.id
    }

    /// The private or returned owner can start shutdown even after every
    /// external DELETE grant has been revoked.
    pub fn begin_close(&self) -> Result<(), Error> {
        self.queue.0.acquire(|state| {
            self.queue.check(state, self.id)?;
            state.close();
            Ok(())
        })?
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CloseProgress {
    Pending,
    Retired,
}

impl<const N: usize> Queue<N> {
    /// Discover and settle one reservation whose original authority ended.
    /// The fair cursor advances on every probe, including an empty position.
    pub fn advance_producer(&self, id: QueueId, mode: TurnMode) -> Result<bool, Error> {
        let candidate = self.0.acquire(|state| {
            self.check(state, id)?;
            let index = state.scan;
            state.scan = (index + 1) % N;
            Ok::<_, Error>(match state.positions.at(id, index) {
                Some((key, MessageState::Reserved(producer))) => Some((key, *producer)),
                _ => None,
            })
        })??;
        let Some((key, producer)) = candidate else {
            return Ok(false);
        };
        let mut work = TurnWorkspace::<{ 2 + HOLDING_TURNS }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        plan.insert(&self.0).expect("original queue");
        let discovered = producer.plan(&mut plan);
        plan.acquire(mode, |held| {
            // The Unit may have ended even while its Cage handle remains
            // valid. Both facts are observed under the original Turns.
            let live = producer.require_live(held);
            let authority = live.and_then(|()| {
                discovered.and_then(|()| producer.check_authority(held, id))
            });
            let state = self.locked(held, id)?;
            let Ok(original) = state.entry(key) else {
                return Ok(false);
            };
            if !matches!(*original, MessageState::Reserved(found) if producer == found) {
                return Ok(false);
            }
            match authority {
                Ok(_) => Ok(false),
                Err(
                    Error::Pend(
                        crate::basis::pend::Error::Revoked
                        | crate::basis::pend::Error::Receiver
                        | crate::basis::pend::Error::Exhausted,
                    )
                    | Error::Unit(crate::basis::unit::Error::NotLive | crate::basis::unit::Error::Gone),
                ) => {
                    state.remove(key);
                    Ok(true)
                }
                Err(error) => Err(error),
            }
        })?
    }

    /// Settle one FIFO position or retire the original already closed queue.
    pub(crate) fn advance_close_local(
        &self,
        id: QueueId,
        mode: TurnMode,
    ) -> Result<CloseStep, Error> {
        let step = self.0.acquire(|state| {
            self.check(state, id)?;
            if !state.closing() {
                return Err(Error::Scope);
            }
            let Some(key) = state.front(id) else {
                if state.has_observations() {
                    return Ok(Work::Pending);
                }
                state.retire();
                return Ok(Work::Complete);
            };
            match *state.entry(key)? {
                MessageState::Claimed(_, claim) => Ok(Work::Claim(claim.request)),
                MessageState::Published(Message::Payload(payload)) => {
                    Ok(Work::Payload(MessageId(key), payload))
                }
                _ => {
                    state.remove(key);
                    Ok(Work::Pending)
                }
            }
        })??;
        match step {
            Work::Complete => Ok(CloseStep::Retired),
            Work::Pending => Ok(CloseStep::Pending),
            Work::Claim(request) => Ok(CloseStep::Claim(request)),
            Work::Payload(message, payload) => {
                let mut work = TurnWorkspace::<2>::new();
                let mut plan = work.plan();
                plan.insert(&self.0).expect("original Copy queue");
                payload.plan(&mut plan);
                plan.acquire(mode, |held| {
                    let state = self.locked(held, id)?;
                    if state.front(id) != Some(message.0)
                        || !matches!(*state.entry(message.0)?, MessageState::Published(Message::Payload(found)) if found == payload)
                    {
                        return Ok(CloseStep::Pending);
                    }
                    payload.retire(held)?;
                    self.locked(held, id)?.remove(message.0);
                    Ok(CloseStep::Pending)
                })?
            }
        }
    }
}

enum Work {
    Complete,
    Pending,
    Claim(PullKey),
    Payload(MessageId, super::super::PayloadRef),
}

pub(crate) enum CloseStep {
    Retired,
    Pending,
    Claim(PullKey),
}
