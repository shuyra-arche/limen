//! Copy the original claim identity, never the controller's completion authority.
use super::{BindingId, Error, InterruptSource, Link};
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

#[derive(Clone, Copy)]
pub(super) struct Delivery {
    last: Option<u64>,
    claim: Option<ClaimId>,
    pending: bool,
    active: Option<Batch>,
    round: u64,
}

impl Delivery {
    pub(super) const EMPTY: Self = Self {
        last: None,
        claim: None,
        pending: false,
        active: None,
        round: 0,
    };

    pub(super) fn drained(&self) -> bool {
        self.claim.is_none() && !self.pending && self.active.is_none()
    }

    pub(super) fn cancel(&mut self) {
        self.pending = false;
        // A worker can still own the current batch. It must return it.
    }

    fn accept(&mut self, id: ClaimId) -> Result<(), Error> {
        if self.claim.is_some() {
            return Err(Error::Pending);
        }
        if self.last.is_some_and(|old| old >= id.round()) {
            return Err(Error::Stale);
        }
        self.last = Some(id.round());
        self.claim = Some(id);
        Ok(())
    }
}

enum Effect {
    Software,
    Claim(ClaimId, bool),
    Take,
    Publish(Batch),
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
            let d = &mut state.original(id)?.hardware.delivery;
            if d.claim != Some(claim) {
                return Err(Error::Stale);
            }
            d.claim = None;
            Ok(())
        })?
    }

    pub fn take(&'static self, id: BindingId, mode: TurnMode) -> Result<Batch, Error> {
        self.deliver(id, Effect::Take, mode)?.ok_or(Error::Pending)
    }

    pub fn publish(&'static self, batch: Batch, mode: TurnMode) -> Result<(), Error> {
        self.deliver(batch.binding, Effect::Publish(batch), mode)
            .map(|_| ())
    }

    /// Reclaim only the exact unfinished batch. Losing the original worker
    /// cannot cause duplicate publication: old tickets no longer match.
    pub fn recover(&'static self, batch: Batch) -> Result<(), Error> {
        let id = batch.binding;
        let keys = self.state.acquire(|state| {
            let (binding, link) = state.lookup(id)?;
            Ok::<_, Error>(match link {
                Link::Bound(_) => Some(binding.keys()),
                Link::Shutting => None,
            })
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
            let (binding, link) = held.access(&self.state).expect("IRQ record").lookup(id)?;
            if binding.hardware.delivery.active != Some(batch) {
                return Err(Error::Stale);
            }
            let mut pending = matches!(link, Link::Bound(_));
            if pending {
                if keys != Some(binding.keys()) {
                    return Err(Error::Stale);
                }
                for key in keys.into_iter().flatten() {
                    match key.check_admission(held) {
                        Ok(()) => {}
                        Err(crate::basis::pend::Error::Revoked) => pending = false,
                        Err(error) => return Err(super::SourceError::from(error).into()),
                    }
                }
            }
            let d = &mut held
                .access(&self.state)
                .expect("IRQ record")
                .original(id)?
                .hardware
                .delivery;
            d.active = None;
            d.pending = pending;
            Ok(())
        })?
    }

    /// Find an abandoned ticket through its owning record. The caller
    /// coordinates worker handoff. No ticket itself is a hardware claim.
    pub fn outstanding(&self, id: BindingId) -> Result<Option<Batch>, Error> {
        self.state
            .acquire(|state| Ok(state.original(id)?.hardware.delivery.active))?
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
            let hw = &held
                .access(&self.state)
                .expect("IRQ record")
                .original(id)?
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
                    if !hw.completed() {
                        return Err(Error::Pending);
                    }
                    next.accept(claim)?;
                    if defer {
                        next.pending = true
                    }
                    !defer
                }
                Effect::Take => {
                    if !next.pending || next.active.is_some() {
                        return Err(Error::Pending);
                    }
                    next.round = next.round.checked_add(1).ok_or(Error::Exhausted)?;
                    next.pending = false;
                    next.active = Some(Batch {
                        binding: id,
                        round: next.round,
                    });
                    result = next.active;
                    false
                }
                Effect::Publish(batch) => {
                    if next.active != Some(batch) {
                        return Err(Error::Stale);
                    }
                    next.active = None;
                    true
                }
            };
            if raise {
                current.tick.raise_held(held, current.holding)?;
            }
            held.access(&self.state)
                .expect("IRQ record")
                .original(id)
                .expect("same binding")
                .hardware
                .delivery = next;
            Ok(result)
        })?
    }
}
