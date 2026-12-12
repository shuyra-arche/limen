//! Admit and settle an exact FIFO Pull together with the receiving Cage.
use super::{Error, Queue};
use crate::{
    basis::{
        cage::{CageOwner, CopyDelivery, CopyReceive, LocalHandle},
        copy::{
            self, Payload, Permit, PreparedPull, PullKey, PullOutcome, PullSlot, PullState,
            QueueId, Rights,
        },
        pend::{HOLDING_AUTHORITY_TURNS, HOLDING_PINS, HoldingAccess},
    },
    cross::{
        continuation::Current,
        holding::{Admission, CAGE_AUTHORITY_TURNS, HoldingSource, SourceError},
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
        self.claim_into(
            id,
            HoldingSource::from(authority).discover()?,
            destination,
            request,
            mode,
        )
    }

    /// Bind this Pull to the actual proxy Unit and installed PULL position.
    /// The receiver delegates only its exact prepaid destination.
    pub fn claim_from(
        &self,
        current: &Current,
        handle: LocalHandle,
        id: QueueId,
        destination: CopyDelivery,
        request: &'static PullSlot,
        mode: TurnMode,
    ) -> Result<PullKey, Error> {
        let cage = current.cage_source()?.ok_or(SourceError::Protection)?;
        let source = HoldingSource::from((cage, handle)).discover()?;
        self.claim_into(id, source, destination, request, mode)
    }

    fn claim_into(
        &self,
        id: QueueId,
        source: Admission<Permit>,
        destination: CopyDelivery,
        request: &'static PullSlot,
        mode: TurnMode,
    ) -> Result<PullKey, Error> {
        let unit = source.unit()?;
        let mut work = TurnWorkspace::<{ 3 + CAGE_AUTHORITY_TURNS }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        self.plan(&mut plan);
        request.plan(&mut plan);
        source.plan_authority(&mut plan)?;
        destination.plan(&mut plan);
        plan.acquire(mode, |held| {
            let authority = source.holding(held)?;
            authority.resolve(held)?.check(id, Rights::PULL)?;
            let claim = match self.prepare_pull(held, id, request, unit, authority, destination)? {
                PreparedPull::Replay(key) => return Ok(key),
                PreparedPull::Fresh(claim) => claim,
            };
            let (message, payload) = self.published_head(held, id)?;
            if matches!(payload, Payload::Inline(_)) && !destination.wants_bytes() {
                return Err(crate::basis::cage::Error::TypeMismatch.into());
            }
            destination.check(held, id, payload.length())?;
            self.accept_claim(held, message, claim);
            Ok(claim.request)
        })?
    }

    pub fn receive(&self, request: PullKey, mode: TurnMode) -> Result<PullOutcome, Error> {
        let (message, payload, claim) = match self.discover_claim(request)? {
            PullState::Finished(result) => return Ok(result),
            PullState::Claimed(message, payload, claim) => (message, payload, claim),
        };
        let id = message.queue();
        let mut work = TurnWorkspace::<{ 9 + HOLDING_AUTHORITY_TURNS }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        self.plan(&mut plan);
        request.plan(&mut plan);
        claim.destination.plan(&mut plan);
        let authority = claim.plan_consumer(&mut plan);
        if let Payload::Snapshot(payload) = payload
            && let Err(error) = payload.plan_delivery(&mut plan, claim.destination.wants_bytes())
        {
            return request.recall()?.ok_or_else(|| error.into());
        }
        plan.acquire(mode, |held| {
            if let Some(result) = request.finished(held, message)? {
                return Ok(result);
            }
            let (publication, current) = self.pending_claim(held, message, request)?;
            current.check_consumer(held, id, authority)?;
            let payload = publication.payload;
            let producer = publication.producer;
            let length = payload.length();
            current.destination.check(held, id, length)?;
            match payload {
                Payload::Inline(bytes) => current
                    .destination
                    .publish_bytes(held, message, producer, bytes),
                Payload::Snapshot(payload) if current.destination.wants_bytes() => {
                    let bytes = payload.copy_bytes(held)?;
                    payload.retire(held)?;
                    current
                        .destination
                        .publish_bytes(held, message, producer, bytes);
                }
                Payload::Snapshot(payload) => {
                    current
                        .destination
                        .deliver_payload(held, producer, payload)?;
                }
            }
            let result = PullOutcome::Delivered;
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
        let mut work = TurnWorkspace::<{ 4 + HOLDING_AUTHORITY_TURNS }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        self.plan(&mut plan);
        claim.request.plan(&mut plan);
        claim.destination.plan(&mut plan);
        let authority = claim.plan_consumer(&mut plan);
        plan.acquire(mode, |held| {
            match claim.request.finished(held, message) {
                Ok(None) => {}
                Ok(Some(_)) | Err(copy::Error::Gone) => return Ok(false),
                Err(error) => return Err(error.into()),
            }
            let (shutting, payload, current) =
                self.recovering_claim(held, message, claim.request)?;
            let recovery = match current.check_consumer(held, id, authority) {
                Ok(()) => {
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
                    copy::Error::Pend(
                        crate::basis::pend::Error::Revoked
                        | crate::basis::pend::Error::Receiver
                        | crate::basis::pend::Error::Exhausted,
                    )
                    | copy::Error::Unit(
                        crate::basis::unit::Error::NotLive | crate::basis::unit::Error::Gone,
                    ),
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
