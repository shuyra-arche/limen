//! Original Pull request position, generation and settled history.

use crate::utils::{
    identity::treaty::{Generation, LocalPosition, Location, Outcome},
    sync::treaty::{TurnAccess, TurnLock, TurnPlan},
};

use super::{Claim, Error, MessageId, Permit, Queue, QueueId};
use crate::basis::{
    cage::{CopyDelivery, LocalReceive},
    pend::{HoldingAccess, HoldingIdentity},
    unit::{UnitId, UnitLocator},
};

/// Equality evidence survives settlement without retaining acting authority.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Parties {
    unit: Option<UnitId>,
    holding: HoldingIdentity,
    destination: LocalReceive,
}

impl Claim {
    fn parties(self) -> Parties {
        Parties {
            unit: self.unit.map(UnitLocator::id),
            holding: self.authority.reference().identity(),
            destination: self.destination.identity(),
        }
    }

    pub(super) fn finish(self, held: &mut TurnAccess<'_>, message: MessageId, result: PullOutcome) {
        let record = held.access(self.request.record()).expect("original Pull");
        assert_eq!(record.generation, Some(self.request.0.generation));
        assert_eq!(record.state.pending(), Some(&message));
        record.state.resolve(Settled {
            message,
            parties: self.parties(),
            result,
        });
    }
}

struct Settled {
    message: MessageId,
    parties: Parties,
    result: PullOutcome,
}

pub(crate) enum PreparedPull {
    Replay(PullKey),
    Fresh(Claim),
}

/// The claimant learns only settlement. The receiving Cage owns the result.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PullOutcome {
    Delivered,
    Cancelled,
}

// Until settlement the FIFO Claim owns the parties. Only the exact message
// is needed here to find that Claim under the joint Turn.
type PullRecord = LocalPosition<Outcome<MessageId, Settled>>;

/// One prepaid original Pull, independent of both the FIFO and the Cage result.
pub struct PullSlot(TurnLock<PullRecord>);

/// A claimant may acknowledge this generation. Only the owner of the
/// original PullSlot can recover its next occupant through `current`.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct PullKey(Location<PullSlot>);

impl PullSlot {
    pub const fn new() -> Self {
        Self(TurnLock::new(PullRecord {
            generation: None,
            audience: (),
            state: Outcome::Vacant,
        }))
    }

    pub(crate) fn plan<'a>(&'a self, plan: &mut TurnPlan<'a, '_>) {
        plan.insert(&self.0).expect("original Pull slot");
    }

    fn at(&'static self, generation: Generation) -> PullKey {
        PullKey(Location {
            storage: self,
            generation,
        })
    }

    /// Recover the accepted request when the claimant lost its return value.
    pub fn current(&'static self) -> Result<Option<PullKey>, Error> {
        Ok(self.0.acquire(|record| {
            record
                .occupied_generation()
                .map(|generation| self.at(generation))
        })?)
    }
}

impl<const N: usize> Queue<N> {
    /// Compare the original parties before inspecting any later FIFO head.
    pub(crate) fn prepare_pull(
        &self,
        held: &mut TurnAccess<'_>,
        id: QueueId,
        slot: &'static PullSlot,
        unit: Option<UnitLocator>,
        authority: HoldingAccess<Permit>,
        destination: CopyDelivery,
    ) -> Result<PreparedPull, Error> {
        if !self.owns(id) {
            return Err(Error::Gone);
        }
        let record = held.access(&slot.0).expect("original Pull receiver");
        let claim = |generation| Claim {
            request: slot.at(generation),
            unit,
            authority,
            destination,
        };
        if record.state.is_vacant() {
            let next = record.next_generation().ok_or(Error::IdentityExhausted)?;
            return Ok(PreparedPull::Fresh(claim(next)));
        }
        let replay = claim(record.generation.expect("accepted Pull"));
        let original = match &record.state {
            Outcome::Pending(message) if message.queue() == id => {
                let message = *message;
                let (_, _, pending) = self.recovering_claim(held, message, replay.request)?;
                pending.parties()
            }
            Outcome::Ready(settled) if settled.message.queue() == id => settled.parties,
            _ => return Err(Error::Conflict),
        };
        if replay.parties() != original {
            return Err(Error::Conflict);
        }
        Ok(PreparedPull::Replay(replay.request))
    }
}

impl Default for PullSlot {
    fn default() -> Self {
        Self::new()
    }
}

impl PullKey {
    fn record(self) -> &'static TurnLock<PullRecord> {
        &self.0.storage.0
    }

    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        self.0.storage.plan(plan);
    }

    pub(crate) fn finished(
        self,
        held: &mut TurnAccess<'_>,
        message: MessageId,
    ) -> Result<Option<PullOutcome>, Error> {
        let (original, result) = self.check(held.access(self.record()).expect("original Pull"))?;
        if original != message {
            return Err(Error::Conflict);
        }
        Ok(result)
    }

    fn check(self, record: &PullRecord) -> Result<(MessageId, Option<PullOutcome>), Error> {
        if record.generation != Some(self.0.generation) {
            return Err(Error::Gone);
        }
        match &record.state {
            Outcome::Pending(message) => Ok((*message, None)),
            Outcome::Ready(settled) => Ok((settled.message, Some(settled.result))),
            _ => Err(Error::Gone),
        }
    }

    pub fn recall(self) -> Result<Option<PullOutcome>, Error> {
        self.original().map(|(_, result)| result)
    }

    pub fn forget(self) -> Result<(), Error> {
        self.record().acquire(|record| {
            self.check(record)?;
            // Retain the generation. Only the next fresh Claim needs a successor.
            record
                .state
                .forget(|_| None)
                .then_some(())
                .ok_or(Error::Busy)
        })?
    }

    pub(super) fn publish(self, held: &mut TurnAccess<'_>, message: MessageId) {
        let record = held.access(self.record()).expect("preflighted Pull");
        assert!(record.state.is_vacant());
        record.advance(self.0.generation, Outcome::Pending(message));
    }

    pub(super) fn original(self) -> Result<(MessageId, Option<PullOutcome>), Error> {
        self.record().acquire(|record| self.check(record))?
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/copy/pull.rs"]
mod tests;
