//! The queue owns the claimed head. Publish and settle it with its exact Pull.
use crate::basis::copy::{
    Error, MessageId, Payload, Permit, Publication, PullKey, PullOutcome, Queue, QueueId,
    message::Message,
};
use crate::{
    basis::{cage::CopyDelivery, pend::HoldingAccess, unit::UnitLocator},
    utils::{
        identity::treaty::Key,
        sync::treaty::{TurnAccess, TurnPlan},
    },
};

#[derive(Clone, Copy)]
pub(crate) struct Claim {
    pub(crate) unit: Option<UnitLocator>,
    pub(crate) request: PullKey,
    pub(crate) authority: HoldingAccess<Permit>,
    pub(crate) destination: CopyDelivery,
}

impl Claim {
    pub(crate) fn plan_consumer(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        if let Some(unit) = self.unit {
            unit.plan(plan);
        }
        Ok(self.authority.plan_authority(plan)?)
    }

    pub(crate) fn check_consumer(
        self,
        held: &mut TurnAccess<'_>,
        id: QueueId,
        planned: Result<(), Error>,
    ) -> Result<(), Error> {
        if let Some(unit) = self.unit {
            unit.require_live(held)?;
        }
        planned?;
        self.authority
            .resolve(held)?
            .check(id, crate::basis::copy::Rights::PULL)
    }
}

pub(crate) enum PullState {
    Finished(PullOutcome),
    Claimed(MessageId, Payload, Claim),
}

impl<const N: usize> Queue<N> {
    pub(crate) fn check_maximum(
        &self,
        held: &mut TurnAccess<'_>,
        id: QueueId,
        maximum: usize,
    ) -> Result<(), Error> {
        let limits = self.locked(held, id)?.open()?;
        if maximum > limits.message_bytes {
            return Err(Error::Capacity);
        }
        Ok(())
    }

    pub(crate) fn discover_head(&self, id: QueueId) -> Result<(MessageId, Publication), Error> {
        self.inspect(id, |state| {
            state.open()?;
            let key = state.front(id).ok_or(Error::Busy)?;
            let Message::Published(publication) = *state.entry(key)? else {
                return Err(Error::Busy);
            };
            Ok((MessageId(key), publication))
        })?
    }

    /// A synchronous Pull has no claim that survives the joint Turn.
    /// Recheck the exact immutable head before any write to the destination.
    pub(crate) fn pull_held(
        &self,
        held: &mut TurnAccess<'_>,
        message: MessageId,
        expected: Payload,
        authority: HoldingAccess<Permit>,
        destination: CopyDelivery,
    ) -> Result<(), Error> {
        let id = message.queue();
        authority
            .resolve(held)?
            .check(id, crate::basis::copy::Rights::PULL)?;
        let state = self.locked(held, id)?;
        state.open()?;
        if state.front(id) != Some(message.0) {
            return Err(Error::Conflict);
        }
        let Message::Published(publication) = *state.entry(message.0)? else {
            return Err(Error::Busy);
        };
        match (expected, publication.payload) {
            (Payload::Inline(_), Payload::Inline(_)) => (),
            (Payload::Snapshot(a), Payload::Snapshot(b)) if a == b => (),
            _ => return Err(Error::Conflict),
        }
        destination.check(held, id, publication.payload.length())?;
        publication.deliver(held, message, destination)?;
        self.locked(held, id).expect("same queue").remove(message.0);
        Ok(())
    }

    pub(crate) fn published_head(
        &self,
        held: &mut TurnAccess<'_>,
        id: QueueId,
    ) -> Result<(MessageId, Payload), Error> {
        let state = self.locked(held, id)?;
        state.open()?;
        let key = state.front(id).ok_or(Error::Busy)?;
        match *state.entry(key)? {
            Message::Published(publication) => Ok((MessageId(key), publication.payload)),
            _ => Err(Error::Busy),
        }
    }

    pub(crate) fn accept_claim(
        &self,
        held: &mut TurnAccess<'_>,
        original: MessageId,
        claim: Claim,
    ) {
        let state = self
            .locked(held, original.queue())
            .expect("preflighted queue");
        assert_eq!(state.front(original.queue()), Some(original.0));
        let (_, head) = state.positions.entry_mut(original.0);
        head.claim(claim);
        claim.request.publish(held, original, claim);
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
            Ok((publication, claim)) => Ok(PullState::Claimed(message, publication.payload, claim)),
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
    ) -> Result<(Publication, Claim), Error> {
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
        let (publication, claim) = Self::claim_at(state, message.0, request)?;
        Ok((state.closing(), publication.payload, claim))
    }

    pub(crate) fn settle_claim(
        &self,
        held: &mut TurnAccess<'_>,
        message: MessageId,
        request: PullKey,
        result: PullOutcome,
    ) {
        let state = self.locked(held, message.queue()).expect("validated queue");
        let (publication, _) =
            Self::claim_at(state, message.0, request).expect("preflighted original claim");
        match result {
            PullOutcome::Delivered => state.remove(message.0),
            PullOutcome::Cancelled => {
                // Restore the same publication without relinking or refunding it.
                let (_, head) = state.positions.entry_mut(message.0);
                *head = Message::Published(publication);
            }
        }
        request.finish(held, message, result);
    }

    fn claim_at(
        state: &super::State<N>,
        message: Key<QueueId>,
        request: PullKey,
    ) -> Result<(Publication, Claim), Error> {
        if state.front(message.scope()) != Some(message) {
            return Err(Error::Conflict);
        }
        let Message::Claimed(publication, claim) = *state.entry(message)? else {
            return Err(Error::Conflict);
        };
        if claim.request != request {
            return Err(Error::Conflict);
        }
        Ok((publication, claim))
    }
}
