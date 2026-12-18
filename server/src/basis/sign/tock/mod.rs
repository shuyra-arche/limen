//! A wait set owns the decision, outstanding members and exact retirement.

use crate::utils::identity::treaty::{InlineTable, Key, ReserveError};
use core::num::NonZeroU64;

mod decision;
mod index;
mod timing;

use super::SignId;
pub(crate) use decision::Decision;
pub use decision::{WaitOutcome, WaitResult};
pub(crate) use timing::ObservationDeadline;
use timing::Timing;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct WaitSetId(pub(crate) usize);

/// A single decision in its resident wait set.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct TockId(Key<WaitSetId, NonZeroU64>);

impl TockId {
    pub(crate) fn slot(self) -> usize {
        self.0.slot()
    }

    pub(crate) fn owner(self) -> WaitSetId {
        self.0.scope()
    }
}

pub(crate) const DEADLINE_MEMBER: u8 = u32::BITS as u8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Member {
    pub(crate) wait: TockId,
    pub(crate) index: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WaitError {
    Capacity,
    IdentityExhausted,
    Gone,
    State,
}

impl From<ReserveError> for WaitError {
    fn from(error: ReserveError) -> Self {
        match error {
            ReserveError::IdentityExhausted => Self::IdentityExhausted,
            ReserveError::Capacity | ReserveError::OutputOccupied => Self::Capacity,
        }
    }
}

struct Wait<Target> {
    target: Target,
    timing: Timing,
    sources: u32,
    // Selection changes one fact. The original target and outstanding
    // registrations remain here until the last member and recipient settle.
    decision: Option<Decision>,
}

impl<Target> Wait<Target> {
    /// Source bits belong to their registrations. Only the original deadline
    /// registration contributes bit 32, even when the clock still serves us.
    fn remaining(&self) -> u64 {
        let deadline = matches!(self.timing, Timing::Registered(_));
        u64::from(self.sources) | (u64::from(deadline) << DEADLINE_MEMBER)
    }

    fn includes(&self, index: u8) -> bool {
        self.remaining() & (1_u64 << index) != 0
    }
}

pub(crate) struct Tocks<Target, const CAPACITY: usize> {
    owner: Option<WaitSetId>,
    records: InlineTable<Wait<Target>, CAPACITY, NonZeroU64>,
    plain_cursor: usize,
    clock_cursor: usize,
    resolved: usize,
    // All finite waits remain reachable from their original service cursor.
    clock: Option<(SignId, usize)>,
}

impl<Target: Copy + Eq, const CAPACITY: usize> Tocks<Target, CAPACITY> {
    pub(crate) const fn new() -> Self {
        Self {
            owner: None,
            records: InlineTable::inline(),
            plain_cursor: 0,
            clock_cursor: 0,
            resolved: 0,
            clock: None,
        }
    }

    pub(crate) fn arm(&mut self, owner: WaitSetId, target: Target) -> Result<TockId, WaitError> {
        if self.owner.is_some_and(|original| original != owner) {
            return Err(WaitError::Gone);
        }
        let key = self.records.next_key()?;
        self.records.publish_next(
            key,
            Wait {
                target,
                timing: Timing::Untimed,
                sources: 0,
                decision: None,
            },
        );
        self.owner = Some(owner);
        Ok(TockId(key.in_scope(owner)))
    }

    pub(crate) fn bind_members(&mut self, id: TockId, target: Target, count: u8) {
        let original = self.original_mut(id, target).expect("new Tock");
        assert!(original.decision.is_none());
        assert!(count > 0 && count <= DEADLINE_MEMBER);
        assert_eq!(original.sources, 0);
        original.sources = u32::MAX >> (DEADLINE_MEMBER - count);
    }

    pub(crate) fn includes(&self, member: Member, target: Target) -> Result<bool, WaitError> {
        if member.index > DEADLINE_MEMBER {
            return Err(WaitError::Gone);
        }
        Ok(self.original(member.wait, target)?.includes(member.index))
    }

    pub(crate) fn release_member(&mut self, member: Member, target: Target) {
        // Only the exact deadline cleanup operation can return its bit.
        assert!(member.index < DEADLINE_MEMBER);
        let original = self
            .original_mut(member.wait, target)
            .expect("original Tock");
        assert!(
            original.decision.is_some(),
            "member retires only after selection"
        );
        let source = 1_u32 << member.index;
        assert_ne!(original.sources & source, 0);
        original.sources &= !source;
    }

    pub(crate) fn decision(
        &self,
        id: TockId,
        target: Target,
    ) -> Result<Option<(WaitResult, bool)>, WaitError> {
        let original = self.original(id, target)?;
        Ok(original
            .decision
            .map(|winner| (winner.result(), original.remaining() == 0)))
    }

    pub(crate) fn select_member(
        &mut self,
        member: Member,
        target: Target,
        outcome: WaitOutcome,
    ) -> Result<(), WaitError> {
        let decision = Decision::from_source(member.index, outcome)?;
        self.decide(member.wait, target, |wait| {
            wait.includes(member.index)
                .then_some(decision)
                .ok_or(WaitError::Gone)
        })?;
        Ok(())
    }

    fn original(&self, id: TockId, target: Target) -> Result<&Wait<Target>, WaitError> {
        if Some(id.owner()) != self.owner {
            return Err(WaitError::Gone);
        }
        self.records
            .get(id.0.local())
            .filter(|wait| wait.target == target)
            .ok_or(WaitError::Gone)
    }

    fn original_mut(&mut self, id: TockId, target: Target) -> Result<&mut Wait<Target>, WaitError> {
        if Some(id.owner()) != self.owner {
            return Err(WaitError::Gone);
        }
        self.records
            .get_mut(id.0.local())
            .filter(|wait| wait.target == target)
            .ok_or(WaitError::Gone)
    }

    /// Validate the original live registration before committing its Unit's End.
    pub(crate) fn check_wait(&self, id: TockId, target: Target) -> Result<(), WaitError> {
        self.original(id, target).map(|_| ())
    }

    /// Roll back a private arm before the enclosing joint transition publishes.
    pub(crate) fn unarm(&mut self, id: TockId, target: Target) -> Result<(), WaitError> {
        let wait = self.original(id, target)?;
        if wait.decision.is_some() || wait.timing != Timing::Untimed || wait.sources != 0 {
            return Err(WaitError::State);
        }
        // Preparation already consumed this identity; rollback cannot
        // allow a delayed candidate to resolve a later wait.
        self.recycle(id);
        Ok(())
    }

    /// Source, timeout and target cancellation compete for one decision.
    /// Each caller validates its own evidence even when a winner already exists.
    fn decide(
        &mut self,
        id: TockId,
        target: Target,
        select: impl FnOnce(&Wait<Target>) -> Result<Decision, WaitError>,
    ) -> Result<Decision, WaitError> {
        let wait = self.original_mut(id, target)?;
        let candidate = select(wait)?;
        if let Some(winner) = wait.decision {
            return Ok(winner);
        }
        wait.decision = Some(candidate);
        self.resolved += 1;
        Ok(candidate)
    }

    /// The caller holds the exact Unit or admission cancellation evidence.
    pub(crate) fn cancel(&mut self, id: TockId, target: Target) -> Result<WaitOutcome, WaitError> {
        let winner = self.decide(id, target, |_| Ok(Decision::Cancelled { source: None }))?;
        Ok(winner.result().outcome)
    }

    pub(crate) fn needs_service(&self) -> bool {
        self.resolved != 0
    }

    pub(crate) fn has_waits(&self) -> bool {
        !self.records.is_empty()
    }

    fn recycle(&mut self, id: TockId) {
        self.records
            .remove_settled(id.0.local())
            .expect("original Tock");
        if !self.has_waits() {
            self.owner = None;
        }
    }

    /// Finish only after the original target can receive the exact winner.
    pub(crate) fn retire(&mut self, id: TockId, target: Target) -> Result<(), WaitError> {
        let observation = self.original(id, target)?;
        if observation.decision.is_none() || observation.remaining() != 0 {
            return Err(WaitError::State);
        }
        if let Timing::Cleared(original) = observation.timing {
            let (clock, waits) = self.clock.as_mut().expect("original finite wait");
            assert_eq!(*clock, original);
            *waits -= 1;
            if *waits == 0 {
                self.clock = None;
            }
        }
        self.resolved -= 1;
        self.recycle(id);
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/sign/tock.rs"]
mod tests;
