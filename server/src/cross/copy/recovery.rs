//! Joint settlement of the exact claimed message and original Cage receive.

use crate::{
    basis::{
        copy::{self, CloseProgress, CloseStep, PullKey, PullOutcome, PullState, QueueId, Rights},
        pend::{HOLDING_PINS, HOLDING_TURNS},
    },
    metal::sync::treaty::{TurnMode, TurnWorkspace},
};

use super::{Error, Queue};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ServiceProgress {
    Open,
    Shutting,
    Retired,
}

impl<const N: usize> Queue<N> {
    /// Bounded progress for a resident queue, including one without waiters.
    /// The service owner retains the queue identity and repeats this step.
    /// No new caller or explicit Delete is needed to finish last-grant Shut.
    pub fn service(&self, id: QueueId, mode: TurnMode) -> Result<ServiceProgress, Error> {
        self.collect_grants(id, 1)?;
        if !self.is_shutting(id)? {
            self.advance_producer(id, mode)?;
            self.advance_claim(id, mode)?;
        }
        if self.is_shutting(id)? {
            Ok(match self.advance_close(id, mode)? {
                CloseProgress::Pending => ServiceProgress::Shutting,
                CloseProgress::Retired => ServiceProgress::Retired,
            })
        } else {
            Ok(ServiceProgress::Open)
        }
    }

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
            let admitted = match consumer {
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
            current.destination.cancel_original(held)?;
            self.settle_claim(held, message, claim.request, PullOutcome::Cancelled);
            Ok(true)
        })?
    }

    /// Closed heads remain retirement work after joint cancellation and
    /// cannot be observed as readable or claimed again.
    pub fn advance_close(&self, id: QueueId, mode: TurnMode) -> Result<CloseProgress, copy::Error> {
        match self.advance_close_local(id, mode)? {
            CloseStep::Retired => Ok(CloseProgress::Retired),
            CloseStep::Pending => Ok(CloseProgress::Pending),
            CloseStep::Claim(request) => match self.recover(request, mode) {
                Ok(_) | Err(copy::Error::Gone) => Ok(CloseProgress::Pending),
                Err(error) => Err(error),
            },
        }
    }
}
