//! Copy the original claim identity, never the controller's completion authority.
use super::{BindingId, Error, InterruptSource};
use crate::{
    basis::pend::{CHAIN_TURNS, HOLDING_PINS},
    utils::sync::treaty::{TurnMode, TurnWorkspace},
};
use metal::interrupt::treaty::{ClaimId, HardwareClaim};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Batch {
    binding: BindingId,
    round: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Claim {
    Idle(Option<u64>),
    Outstanding(ClaimId),
}

impl Claim {
    fn accept(&mut self, id: ClaimId) -> Result<(), Error> {
        let Self::Idle(last) = self else {
            return Err(Error::Pending);
        };
        if last.is_some_and(|old| old >= id.round()) {
            return Err(Error::Stale);
        }
        *self = Self::Outstanding(id);
        Ok(())
    }

    fn settle(&mut self, id: ClaimId) -> Result<(), Error> {
        if *self != Self::Outstanding(id) {
            return Err(Error::Stale);
        }
        *self = Self::Idle(Some(id.round()));
        Ok(())
    }
}

/// The active worker and the next coalesced notification can coexist.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Dispatch {
    Idle(u64),
    Pending(u64),
    Active { round: u64, queued: bool },
}

impl Dispatch {
    fn queue(&mut self) {
        match self {
            Self::Idle(round) => *self = Self::Pending(*round),
            Self::Pending(_) => {}
            Self::Active { queued, .. } => *queued = true,
        }
    }

    fn cancel(&mut self) {
        match self {
            Self::Idle(_) => {}
            Self::Pending(round) => *self = Self::Idle(*round),
            Self::Active { queued, .. } => *queued = false,
        }
    }

    // The enclosing binding fixes the source and generation. Only an
    // exported worker ticket needs both that identity and the local round.
    fn active(self) -> Option<u64> {
        match self {
            Self::Active { round, .. } => Some(round),
            Self::Idle(_) | Self::Pending(_) => None,
        }
    }

    fn take(&mut self) -> Result<u64, Error> {
        let Self::Pending(last) = *self else {
            return Err(Error::Pending);
        };
        let round = last.checked_add(1).ok_or(Error::Exhausted)?;
        *self = Self::Active {
            round,
            queued: false,
        };
        Ok(round)
    }

    fn finish(&mut self, original: u64, outcome: Outcome) -> Result<(), Error> {
        let Self::Active { round, queued } = *self else {
            return Err(Error::Stale);
        };
        if round != original {
            return Err(Error::Stale);
        }
        *self = match outcome {
            Outcome::Published if queued => Self::Pending(round),
            Outcome::Retry => Self::Pending(round),
            Outcome::Published | Outcome::Cancelled => Self::Idle(round),
        };
        Ok(())
    }
}

enum Outcome {
    Published,
    Retry,
    Cancelled,
}

#[derive(Clone, Copy)]
pub(super) struct Delivery {
    claim: Claim,
    dispatch: Dispatch,
}

impl Delivery {
    pub(super) const EMPTY: Self = Self {
        claim: Claim::Idle(None),
        dispatch: Dispatch::Idle(0),
    };

    pub(super) fn drained(&self) -> bool {
        matches!(self.claim, Claim::Idle(_)) && matches!(self.dispatch, Dispatch::Idle(_))
    }

    pub(super) fn cancel(&mut self) {
        self.dispatch.cancel();
    }
}

enum Effect {
    Software,
    Claim(ClaimId, bool),
    Take,
    Publish(u64),
}

impl<const N: usize> InterruptSource<N> {
    /// Ordinary context only. A physical source must present a real claim.
    pub fn notify(&'static self, id: BindingId, mode: TurnMode) -> Result<(), Error> {
        self.deliver(id, Effect::Software, mode).map(|_| ())
    }

    /// On refusal the native receiver still owns the original claim. On
    /// acceptance its hardware half remains outstanding until settled().
    pub fn receive(
        &'static self,
        id: BindingId,
        claim: &impl HardwareClaim,
        defer: bool,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.deliver(id, Effect::Claim(claim.identity(), defer), mode)
            .map(|_| ())
    }

    /// # Safety
    /// The original receiver has observed Completion::Settled for this
    /// exact claim. An uncertain native response is not settlement.
    pub unsafe fn settled(&self, id: BindingId, claim: ClaimId) -> Result<(), Error> {
        self.state.acquire(|state| {
            self.original(state, id)?
                .hardware
                .delivery
                .claim
                .settle(claim)
        })?
    }

    pub fn take(&'static self, id: BindingId, mode: TurnMode) -> Result<Batch, Error> {
        self.deliver(id, Effect::Take, mode)?.ok_or(Error::Pending)
    }

    pub fn publish(&'static self, batch: Batch, mode: TurnMode) -> Result<(), Error> {
        self.deliver(batch.binding, Effect::Publish(batch.round), mode)
            .map(|_| ())
    }

    /// Reclaim only the exact unfinished batch. Losing the original worker
    /// cannot cause duplicate publication: old tickets no longer match.
    pub fn recover(&'static self, batch: Batch) -> Result<(), Error> {
        let id = batch.binding;
        let keys = self.state.acquire(|state| {
            let binding = self.original(state, id)?;
            Ok::<_, Error>(binding.sender.map(|_| binding.keys()))
        })??;
        let mut work = TurnWorkspace::<{ 2 * CHAIN_TURNS + 1 }>::new();
        let mut pins = [const { None }; 2 * HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        plan.insert(&self.state).expect("IRQ record");
        for key in keys.into_iter().flatten() {
            key.plan_admission(&mut plan)
                .map_err(super::SourceError::from)?;
        }
        plan.acquire(TurnMode::Slow, |held| {
            let binding = self.original(held.access(&self.state).expect("IRQ record"), id)?;
            if binding.hardware.delivery.dispatch.active() != Some(batch.round) {
                return Err(Error::Stale);
            }
            let mut outcome = Outcome::Cancelled;
            if binding.sender.is_some() {
                outcome = Outcome::Retry;
                if keys != Some(binding.keys()) {
                    return Err(Error::Stale);
                }
                for key in keys.into_iter().flatten() {
                    match key.check_admission(held) {
                        Ok(()) => {}
                        Err(crate::basis::pend::Error::Revoked) => outcome = Outcome::Cancelled,
                        Err(error) => return Err(super::SourceError::from(error).into()),
                    }
                }
            }
            let d = &mut self
                .original(held.access(&self.state).expect("IRQ record"), id)?
                .hardware
                .delivery;
            d.dispatch.finish(batch.round, outcome)
        })?
    }

    /// Find an abandoned ticket through its owning record. The caller
    /// coordinates worker handoff. No ticket itself is a hardware claim.
    pub fn outstanding(&self, id: BindingId) -> Result<Option<Batch>, Error> {
        self.state.acquire(|state| {
            Ok(self
                .original(state, id)?
                .hardware
                .delivery
                .dispatch
                .active()
                .map(|round| Batch { binding: id, round }))
        })?
    }

    fn deliver(
        &'static self,
        id: BindingId,
        effect: Effect,
        mode: TurnMode,
    ) -> Result<Option<Batch>, Error> {
        let (keys, sender) = self.live(id)?;
        let mut work = TurnWorkspace::<{ 2 * CHAIN_TURNS + 3 }>::new();
        let mut pins = [const { None }; 2 * HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        self.plan_live(&mut plan, keys, sender)?;
        plan.acquire(mode, |held| {
            let current = self.check_live(held, id, keys)?;
            let hw = &self
                .original(held.access(&self.state).expect("IRQ record"), id)?
                .hardware;
            let mut next = hw.delivery;
            let mut result = None;
            let raise = match effect {
                Effect::Software if hw.context().is_none() => true,
                Effect::Software => return Err(Error::WrongSource),
                Effect::Claim(claim, defer) => {
                    if (claim.controller(), claim.source()) != self.source()
                        || hw.context() != Some(claim.context())
                    {
                        return Err(Error::WrongSource);
                    }
                    if !hw.accepts_claim() {
                        return Err(Error::Pending);
                    }
                    next.claim.accept(claim)?;
                    if defer {
                        next.dispatch.queue();
                    }
                    !defer
                }
                Effect::Take => {
                    result = Some(Batch {
                        binding: id,
                        round: next.dispatch.take()?,
                    });
                    false
                }
                Effect::Publish(round) => {
                    next.dispatch.finish(round, Outcome::Published)?;
                    true
                }
            };
            if raise {
                current.tick.raise_held(held, current.holding)?;
            }
            self.original(held.access(&self.state).expect("IRQ record"), id)
                .expect("same binding")
                .hardware
                .delivery = next;
            Ok(result)
        })?
    }
}

#[cfg(test)]
#[path = "../../../../tests/units/communication/delivery.rs"]
mod tests;
