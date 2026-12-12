//! Admit and settle an exact FIFO Pull together with the receiving Cage.
use super::{Error, Queue};
use crate::{
    basis::{
        cage::{CageOwner, CopyReceive},
        copy::{
            self, Claim, Payload, Permit, PullKey, PullOutcome, PullSlot, PullState, QueueId,
            Receipt, Rights,
        },
        pend::{HOLDING_PINS, HOLDING_TURNS, HoldingAccess},
    },
    utils::sync::treaty::{TurnMode, TurnWorkspace},
};

impl<const N: usize> Queue<N> {
    pub fn claim(
        &self,
        id: QueueId,
        authority: HoldingAccess<Permit>,
        owner: &CageOwner,
        receive: CopyReceive,
        request: &'static PullSlot,
        mode: TurnMode,
    ) -> Result<PullKey, Error> {
        let destination = owner.copy_delivery(receive)?;
        let mut work = TurnWorkspace::<{ 3 + HOLDING_TURNS }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        self.plan(&mut plan);
        request.plan(&mut plan);
        authority.plan(&mut plan)?;
        destination.plan(&mut plan);
        plan.acquire(mode, |held| {
            authority.resolve(held)?.check(id, Rights::PULL)?;
            let token = request.prepare(held)?;
            let (message, payload) = self.published_head(held, id)?;
            if matches!(payload, Payload::Inline(_)) && !destination.wants_bytes() {
                return Err(crate::basis::cage::Error::TypeMismatch.into());
            }
            destination.check(held, id, payload.length())?;
            self.accept_claim(
                held,
                message,
                Claim {
                    request: token,
                    destination,
                    authority,
                },
            );
            Ok(token)
        })?
    }

    pub fn receive(&self, request: PullKey, mode: TurnMode) -> Result<PullOutcome, Error> {
        let (message, payload, claim) = match self.discover_claim(request)? {
            PullState::Finished(result) => return Ok(result),
            PullState::Claimed(message, payload, claim) => (message, payload, claim),
        };
        let id = message.queue();
        let mut work = TurnWorkspace::<{ 8 + HOLDING_TURNS }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        self.plan(&mut plan);
        request.plan(&mut plan);
        claim.destination.plan(&mut plan);
        let authority = claim.authority.plan(&mut plan);
        if let Payload::Snapshot(payload) = payload
            && let Err(error) = payload.plan_delivery(&mut plan, claim.destination.wants_bytes())
        {
            return request.recall()?.ok_or_else(|| error.into());
        }
        plan.acquire(mode, |held| {
            if let Some(result) = request.finished(held, message)? {
                return Ok(result);
            }
            authority?;
            claim.authority.resolve(held)?.check(id, Rights::PULL)?;
            let (payload, current) = self.pending_claim(held, message, request)?;
            let length = payload.length();
            current.destination.check(held, id, length)?;
            match payload {
                Payload::Inline(bytes) => current.destination.publish_bytes(held, bytes),
                Payload::Snapshot(payload) if current.destination.wants_bytes() => {
                    let bytes = payload.copy_bytes(held)?;
                    payload.retire(held)?;
                    current.destination.publish_bytes(held, bytes);
                }
                Payload::Snapshot(payload) => {
                    current.destination.deliver_payload(held, payload)?;
                }
            }
            let result = PullOutcome::Delivered(Receipt { message, length });
            self.settle_claim(held, message, request, result);
            Ok(result)
        })?
    }
}

impl<const N: usize> Queue<N> {
    /// Explicit abandonment, including after the original authority is revoked.
    pub fn recover(&self, request: PullKey, mode: TurnMode) -> Result<PullOutcome, copy::Error> {
        let (message, claim) = match self.discover_claim(request)? {
            PullState::Finished(result) => return Ok(result),
            PullState::Claimed(message, _, claim) => (message, claim),
        };
        let mut work = TurnWorkspace::<3>::new();
        let mut plan = work.plan();
        self.plan(&mut plan);
        request.plan(&mut plan);
        claim.destination.plan(&mut plan);
        plan.acquire(mode, |held| {
            if let Some(result) = request.finished(held, message)? {
                return Ok(result);
            }
            let (_, _, current) = self.recovering_claim(held, message, request)?;
            current.destination.cancel_original(held)?;
            self.settle_claim(held, message, request, PullOutcome::Cancelled);
            Ok(PullOutcome::Cancelled)
        })?
    }

    /// Recheck one original head after a lost recovery hint. A transient
    /// lock failure retains the Claim, while permanent loss of its original
    /// admission restores the same message at the same FIFO position.
    pub fn advance_claim(&self, id: QueueId, mode: TurnMode) -> Result<bool, Error> {
        enum Recovery {
            RetainClaim,
            CancelOriginal,
        }

        let original = self.front_claim(id)?;
        let Some((message, claim)) = original else {
            return Ok(false);
        };
        let mut work = TurnWorkspace::<{ 3 + HOLDING_TURNS }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        self.plan(&mut plan);
        claim.request.plan(&mut plan);
        claim.destination.plan(&mut plan);
        let authority = claim.authority.plan(&mut plan);
        plan.acquire(mode, |held| {
            match claim.request.finished(held, message) {
                Ok(None) => {}
                Ok(Some(_)) | Err(copy::Error::Gone) => return Ok(false),
                Err(error) => return Err(error.into()),
            }
            let (shutting, payload, current) =
                self.recovering_claim(held, message, claim.request)?;
            let consumer = authority.and_then(|()| current.authority.resolve(held));
            let recovery = match consumer {
                Ok(permit) => {
                    permit.check(id, Rights::PULL)?;
                    if shutting {
                        Recovery::CancelOriginal
                    } else {
                        use crate::basis::cage::Error as CageError;
                        match current.destination.check(held, id, payload.length()) {
                            Ok(()) => Recovery::RetainClaim,
                            Err(
                                CageError::Cancelled
                                | CageError::Shutting
                                | CageError::StaleReceive
                                | CageError::Gone
                                | CageError::StaleBinding,
                            ) => Recovery::CancelOriginal,
                            Err(error) => return Err(error.into()),
                        }
                    }
                }
                Err(
                    crate::basis::pend::Error::Revoked
                    | crate::basis::pend::Error::Receiver
                    | crate::basis::pend::Error::Exhausted,
                ) => Recovery::CancelOriginal,
                Err(error) => return Err(error.into()),
            };
            match recovery {
                Recovery::RetainClaim => Ok(false),
                Recovery::CancelOriginal => {
                    current.destination.cancel_original(held)?;
                    self.settle_claim(held, message, claim.request, PullOutcome::Cancelled);
                    Ok(true)
                }
            }
        })?
    }
}
