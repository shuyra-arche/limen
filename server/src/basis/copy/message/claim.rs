//! Original claimed head and its exact relation to Pull history.
use crate::basis::copy::{
    Error, MessageId, Payload, Permit, PullKey, PullOutcome, Queue, QueueId, message::Message,
};
use crate::{
    basis::{cage::CopyDelivery, pend::HoldingAccess},
    sync::treaty::TurnAccess,
    utils::identity::treaty::Key,
};

#[derive(Clone, Copy)]
pub(crate) struct Claim {
    pub(crate) request: PullKey,
    pub(crate) authority: HoldingAccess<Permit>,
    pub(crate) destination: CopyDelivery,
}

pub(crate) enum PullState {
    Finished(PullOutcome),
    Claimed(MessageId, Payload, Claim),
}

impl<const N: usize> Queue<N> {
    pub(crate) fn published_head(
        &self,
        held: &mut TurnAccess<'_>,
        id: QueueId,
    ) -> Result<(MessageId, Payload), Error> {
        let state = self.locked(held, id)?;
        state.open()?;
        let key = state.front(id).ok_or(Error::Busy)?;
        match *state.entry(key)? {
            Message::Published(payload) => Ok((MessageId(key), payload)),
            _ => Err(Error::Busy),
        }
    }

    pub(crate) fn accept_claim(
        &self,
        held: &mut TurnAccess<'_>,
        original: MessageId,
        claim: Claim,
    ) {
        self.locked(held, original.0.scope())
            .expect("preflighted queue")
            .claim(original.0, claim);
        claim.request.publish(held, original);
    }

    pub(crate) fn discover_claim(&self, request: PullKey) -> Result<PullState, Error> {
        let (message, finished) = request.original()?;
        let id = message.0.scope();
        if !self.owns(id) {
            return Err(Error::Gone);
        }
        if let Some(result) = finished {
            return Ok(PullState::Finished(result));
        }
        let claim = self.inspect(id, |state| Self::claim_at(state, message.0, request))?;
        match claim {
            Ok((payload, claim)) => Ok(PullState::Claimed(message, payload, claim)),
            Err(error) => request.recall()?.map(PullState::Finished).ok_or(error),
        }
    }

    pub(crate) fn front_claim(&self, id: QueueId) -> Result<Option<(MessageId, Claim)>, Error> {
        self.inspect(id, |state| {
            let Some(head) = state.front(id) else {
                return Ok(None);
            };
            Ok(match *state.entry(head)? {
                Message::Claimed(_, claim) => Some((MessageId(head), claim)),
                _ => None,
            })
        })?
    }

    pub(crate) fn pending_claim(
        &self,
        held: &mut TurnAccess<'_>,
        message: MessageId,
        request: PullKey,
    ) -> Result<(Payload, Claim), Error> {
        let state = self.locked(held, message.queue())?;
        state.open()?;
        Self::claim_at(state, message.0, request)
    }

    pub(crate) fn recovering_claim(
        &self,
        held: &mut TurnAccess<'_>,
        message: MessageId,
        request: PullKey,
    ) -> Result<(bool, Payload, Claim), Error> {
        let state = self.locked(held, message.queue())?;
        let (payload, claim) = Self::claim_at(state, message.0, request)?;
        Ok((state.closing(), payload, claim))
    }

    pub(crate) fn settle_claim(
        &self,
        held: &mut TurnAccess<'_>,
        message: MessageId,
        request: PullKey,
        result: PullOutcome,
    ) {
        let state = self.locked(held, message.queue()).expect("validated queue");
        match result {
            PullOutcome::Delivered(receipt) => {
                assert_eq!(receipt.message, message);
                state.deliver_claim(message.0, request, receipt.length);
            }
            PullOutcome::Cancelled => {
                state.restore_claim(message.0, request);
            }
        }
        request.finish(held, message, result);
    }

    fn claim_at(
        state: &crate::basis::copy::queue::State<N>,
        message: Key<QueueId>,
        request: PullKey,
    ) -> Result<(Payload, Claim), Error> {
        if state.front(message.scope()) != Some(message) {
            return Err(Error::Conflict);
        }
        let Message::Claimed(payload, claim) = *state.entry(message)? else {
            return Err(Error::Conflict);
        };
        if claim.request != request {
            return Err(Error::Conflict);
        }
        Ok((payload, claim))
    }
}
