//! Admit and settle an exact FIFO Pull together with the receiving Cage.
use super::{Error, Queue};
use crate::{
    basis::{
        cage::{CageOwner, CopyReceive},
        copy::{
            Claim, Message, Permit, PullKey, PullOutcome, PullSlot, PullState, QueueId, Receipt,
            Rights,
        },
        pend::{HOLDING_PINS, HOLDING_TURNS, HoldingAccess},
    },
    metal::sync::treaty::{TurnMode, TurnWorkspace},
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
            if matches!(payload, Message::Inline(_)) && !destination.wants_bytes() {
                return Err(crate::basis::cage::Error::TypeMismatch.into());
            }
            destination.check(held, id, payload.length())?;
            self.accept_claim(
                held,
                message,
                payload,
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
        if let Message::Payload(payload) = payload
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
                Message::Inline(bytes) => current.destination.publish_bytes(held, bytes),
                Message::Payload(payload) if current.destination.wants_bytes() => {
                    let bytes = payload.copy_bytes(held)?;
                    payload.retire(held)?;
                    current.destination.publish_bytes(held, bytes);
                }
                Message::Payload(payload) => {
                    let positions = current.destination.payload_positions(held)?;
                    payload.deliver(held, positions)?;
                    current.destination.publish_payload(held, payload);
                }
            }
            let result = PullOutcome::Delivered(Receipt { message, length });
            self.settle_claim(held, message, request, result);
            Ok(result)
        })?
    }

    /// Recheck one original head after a lost recovery hint. A transient
    /// lock failure retains the Claim, while permanent loss of its original
    /// admission restores the same message at the same FIFO position.
    pub fn advance_claim(&self, id: QueueId, mode: TurnMode) -> Result<bool, Error> {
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
            let Some((shutting, payload, current)) =
                self.recovering_claim(held, message, claim.request)?
            else {
                return Ok(false);
            };
            let producer = authority.and_then(|()| current.authority.resolve(held));
            let admitted = match producer {
                Ok(permit) => {
                    permit.check(id, Rights::PULL)?;
                    true
                }
                Err(
                    crate::basis::pend::Error::Revoked
                    | crate::basis::pend::Error::Receiver
                    | crate::basis::pend::Error::Exhausted,
                ) => false,
                Err(error) => return Err(error.into()),
            };
            if !shutting && admitted {
                use crate::basis::cage::Error as CageError;
                match current.destination.check(held, id, payload.length()) {
                    Ok(()) => return Ok(false),
                    Err(
                        CageError::Cancelled
                        | CageError::Shutting
                        | CageError::StaleReceive
                        | CageError::Gone
                        | CageError::StaleBinding,
                    ) => {}
                    Err(error) => return Err(error.into()),
                }
            }
            self.settle_claim(held, message, claim.request, PullOutcome::Cancelled);
            Ok(true)
        })?
    }
}
