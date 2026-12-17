//! Original Pull request position, generation and settled history.

use core::ptr;

use crate::utils::{
    identity::treaty::{Generation, LocalPosition},
    sync::treaty::{TurnAccess, TurnLock, TurnPlan},
};

use super::{Claim, Error, MessageId, Permit, Queue, QueueId};
use crate::basis::{
    cage::{CopyDelivery, LocalReceive},
    pend::{HoldingAccess, HoldingIdentity},
    unit::{UnitId, UnitLocator},
};

/// Equality evidence survives settlement without retaining acting authority.
struct Pull {
    message: MessageId,
    unit: Option<UnitId>,
    holding: HoldingIdentity,
    destination: LocalReceive,
    result: Option<PullOutcome>,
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

type PullRecord = LocalPosition<Option<Pull>>;

/// One prepaid original Pull, independent of both the FIFO and the Cage result.
pub struct PullSlot(TurnLock<PullRecord>);

#[derive(Clone, Copy)]
pub struct PullKey {
    slot: &'static PullSlot,
    generation: Generation,
}

impl PartialEq for PullKey {
    fn eq(&self, other: &Self) -> bool {
        ptr::eq(self.slot, other.slot) && self.generation == other.generation
    }
}

impl Eq for PullKey {}

impl PullSlot {
    pub const fn new() -> Self {
        Self(TurnLock::new(PullRecord {
            generation: None,
            audience: (),
            state: None,
        }))
    }

    pub(crate) fn plan<'a>(&'a self, plan: &mut TurnPlan<'a, '_>) {
        plan.insert(&self.0).expect("original Pull slot");
    }

    /// Recover the accepted request when the claimant lost its return value.
    pub fn current(&'static self) -> Result<Option<PullKey>, Error> {
        Ok(self.0.acquire(|record| {
            record.state.as_ref().map(|_| PullKey {
                slot: self,
                generation: record.generation.expect("original Pull"),
            })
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
        if let Some(original) = &record.state {
            if original.message.queue() != id
                || original.unit != unit.map(UnitLocator::id)
                || original.holding != authority.reference().identity()
                || original.destination != destination.identity()
            {
                return Err(Error::Conflict);
            }
            return Ok(PreparedPull::Replay(PullKey {
                slot,
                generation: record.generation.expect("original Pull"),
            }));
        }
        let generation = record.next_generation().ok_or(Error::IdentityExhausted)?;
        Ok(PreparedPull::Fresh(Claim {
            request: PullKey { slot, generation },
            unit,
            authority,
            destination,
        }))
    }
}

impl Default for PullSlot {
    fn default() -> Self {
        Self::new()
    }
}

impl PullKey {
    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        self.slot.plan(plan);
    }
    pub(crate) fn finished(
        self,
        held: &mut TurnAccess<'_>,
        message: MessageId,
    ) -> Result<Option<PullOutcome>, Error> {
        let pull = self.check(held.access(&self.slot.0).expect("original Pull"))?;
        if pull.message != message {
            return Err(Error::Conflict);
        }
        Ok(pull.result)
    }

    fn check(self, record: &PullRecord) -> Result<&Pull, Error> {
        if record.generation != Some(self.generation) {
            return Err(Error::Gone);
        }
        record.state.as_ref().ok_or(Error::Gone)
    }

    pub fn recall(self) -> Result<Option<PullOutcome>, Error> {
        self.slot
            .0
            .acquire(|record| Ok(self.check(record)?.result))?
    }

    pub fn forget(self) -> Result<(), Error> {
        self.slot.0.acquire(|record| {
            self.check(record)?.result.ok_or(Error::Busy)?;
            // Retain the generation. Only the next fresh Claim needs a successor.
            record.state = None;
            Ok(())
        })?
    }

    pub(super) fn finish(
        self,
        held: &mut TurnAccess<'_>,
        original: MessageId,
        result: PullOutcome,
    ) {
        let record = held.access(&self.slot.0).expect("original Pull");
        assert_eq!(record.generation, Some(self.generation));
        let pull = record.state.as_mut().expect("preflighted pending Pull");
        assert!(pull.message == original && pull.result.is_none());
        pull.result = Some(result);
    }

    pub(super) fn publish(self, held: &mut TurnAccess<'_>, message: MessageId, claim: Claim) {
        let record = held.access(&self.slot.0).expect("preflighted Pull");
        assert!(record.state.is_none());
        record.advance(
            self.generation,
            Some(Pull {
                message,
                unit: claim.unit.map(UnitLocator::id),
                holding: claim.authority.reference().identity(),
                destination: claim.destination.identity(),
                result: None,
            }),
        );
    }

    pub(super) fn original(self) -> Result<(MessageId, Option<PullOutcome>), Error> {
        self.slot.0.acquire(|record| {
            let pull = self.check(record)?;
            Ok((pull.message, pull.result))
        })?
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/copy/pull.rs"]
mod tests;
