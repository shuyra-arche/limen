//! A wait set owns the decision, outstanding members and exact retirement.

use core::num::NonZeroU64;

mod decision;
mod index;
mod timing;

use super::SignId;
use decision::Cancellation;
pub(crate) use decision::Decision;
pub use decision::{WaitOutcome, WaitResult};
pub(crate) use timing::ObservationDeadline;
use timing::Timing;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct WaitSetId(pub(crate) usize);

/// A single decision in its resident wait set.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct TockId {
    owner: WaitSetId,
    slot: usize,
    pub(in crate::basis::sign) generation: NonZeroU64,
}

impl TockId {
    pub(crate) fn slot(self) -> usize {
        self.slot
    }

    pub(crate) fn owner(self) -> WaitSetId {
        self.owner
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

#[derive(Clone, Copy)]
struct Wait<Target> {
    target: Target,
    timing: Timing,
    sources: u32,
}

impl<Target> Wait<Target> {
    /// Source bits belong to their registrations. Only the original deadline
    /// registration contributes bit 32, even when the clock still serves us.
    fn remaining(&self) -> u64 {
        let deadline = matches!(self.timing, Timing::Registered(_));
        u64::from(self.sources) | (u64::from(deadline) << DEADLINE_MEMBER)
    }
}

#[derive(Clone, Copy)]
enum Slot<Target> {
    Vacant { next: Option<usize> },
    Armed(Wait<Target>),
    Resolved(Wait<Target>, Decision),
    Retired,
}

// An exact live observation, not another stored lifecycle.
enum Live<Target> {
    Armed(Wait<Target>),
    Resolved(Wait<Target>, Decision),
}

impl<Target> Live<Target> {
    fn wait(&self) -> &Wait<Target> {
        match self {
            Self::Armed(wait) | Self::Resolved(wait, _) => wait,
        }
    }

    fn includes(&self, index: u8) -> bool {
        self.wait().remaining() & (1_u64 << index) != 0
    }
}

pub(in crate::basis::sign) struct Record<Target> {
    pub(in crate::basis::sign) generation: NonZeroU64,
    slot: Slot<Target>,
}

pub(crate) struct Tocks<Target, const CAPACITY: usize> {
    owner: Option<WaitSetId>,
    pub(in crate::basis::sign) records: [Record<Target>; CAPACITY],
    unused: usize,
    free: Option<usize>,
    plain_cursor: usize,
    clock_cursor: usize,
    armed: usize,
    resolved: usize,
    // All finite waits remain reachable from their original service cursor.
    clock: Option<(SignId, usize)>,
}

impl<Target: Copy + Eq, const CAPACITY: usize> Tocks<Target, CAPACITY> {
    pub(crate) const fn new() -> Self {
        Self {
            owner: None,
            records: [const {
                Record {
                    generation: NonZeroU64::MIN,
                    slot: Slot::Vacant { next: None },
                }
            }; CAPACITY],
            unused: 0,
            free: None,
            plain_cursor: 0,
            clock_cursor: 0,
            armed: 0,
            resolved: 0,
            clock: None,
        }
    }

    pub(crate) fn arm(&mut self, owner: WaitSetId, target: Target) -> Result<TockId, WaitError> {
        let slot = self.allocate(owner)?;
        self.records[slot].slot = Slot::Armed(Wait {
            target,
            timing: Timing::Untimed,
            sources: 0,
        });
        self.armed += 1;
        Ok(self.id(slot))
    }

    pub(crate) fn bind_members(&mut self, id: TockId, target: Target, count: u8) {
        let Ok(Live::Armed(mut original)) = self.original(id, target) else {
            unreachable!("new Tock");
        };
        assert!(count > 0 && count <= DEADLINE_MEMBER);
        assert_eq!(original.sources, 0);
        original.sources = u32::MAX >> (DEADLINE_MEMBER - count);
        self.records[id.slot].slot = Slot::Armed(original);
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
        let Ok(Live::Resolved(mut original, result)) = self.original(member.wait, target) else {
            unreachable!("member retires only after selection");
        };
        let source = 1_u32 << member.index;
        assert_ne!(original.sources & source, 0);
        original.sources &= !source;
        self.records[member.wait.slot].slot = Slot::Resolved(original, result);
    }

    pub(crate) fn decision(
        &self,
        id: TockId,
        target: Target,
    ) -> Result<Option<(WaitResult, bool)>, WaitError> {
        match self.original(id, target)? {
            Live::Armed(_) => Ok(None),
            Live::Resolved(original, decision) => {
                Ok(Some((decision.result(), original.remaining() == 0)))
            }
        }
    }

    pub(crate) fn select_member(
        &mut self,
        member: Member,
        target: Target,
        outcome: WaitOutcome,
    ) -> Result<(), WaitError> {
        let decision = Decision::from_source(member.index, outcome)?;
        let original = self.original(member.wait, target)?;
        if !original.includes(member.index) {
            return Err(WaitError::Gone);
        }
        self.decide(member.wait, original, decision);
        Ok(())
    }

    fn original(&self, id: TockId, target: Target) -> Result<Live<Target>, WaitError> {
        let record = self.records.get(id.slot).ok_or(WaitError::Gone)?;
        if Some(id.owner()) != self.owner || id.generation != record.generation {
            return Err(WaitError::Gone);
        }
        match record.slot {
            Slot::Armed(original) if target == original.target => Ok(Live::Armed(original)),
            Slot::Resolved(original, decision) if target == original.target => {
                Ok(Live::Resolved(original, decision))
            }
            _ => Err(WaitError::Gone),
        }
    }

    /// Validate the original live registration before committing its Unit's End.
    pub(crate) fn check_wait(&self, id: TockId, target: Target) -> Result<(), WaitError> {
        self.original(id, target).map(|_| ())
    }

    /// Roll back a private arm before the enclosing joint transition publishes.
    pub(crate) fn unarm(&mut self, id: TockId, target: Target) -> Result<(), WaitError> {
        if !matches!(
            self.original(id, target)?,
            Live::Armed(Wait {
                timing: Timing::Untimed,
                sources: 0,
                ..
            })
        ) {
            return Err(WaitError::State);
        }
        self.armed -= 1;
        // Preparation already consumed this identity; rollback cannot
        // allow a delayed candidate to resolve a later wait.
        self.recycle(id.slot);
        Ok(())
    }

    /// Source, timeout and target cancellation compete for one decision.
    /// Each caller validates its own evidence even when a winner already exists.
    fn decide(&mut self, id: TockId, original: Live<Target>, candidate: Decision) -> Decision {
        match original {
            Live::Resolved(_, winner) => winner,
            Live::Armed(wait) => {
                self.records[id.slot].slot = Slot::Resolved(wait, candidate);
                self.armed -= 1;
                self.resolved += 1;
                candidate
            }
        }
    }

    /// The caller holds the exact Unit or admission cancellation evidence.
    pub(crate) fn cancel(&mut self, id: TockId, target: Target) -> Result<WaitOutcome, WaitError> {
        let original = self.original(id, target)?;
        let winner = self.decide(id, original, Decision::Cancelled(Cancellation::Target));
        Ok(winner.result().outcome)
    }

    pub(crate) fn needs_service(&self) -> bool {
        self.resolved != 0
    }

    pub(crate) fn has_waits(&self) -> bool {
        self.armed != 0 || self.resolved != 0
    }

    fn clear_owner(&mut self) {
        if !self.has_waits() {
            self.owner = None;
        }
    }

    /// Finish only after the original target can receive the exact winner.
    pub(crate) fn retire(&mut self, id: TockId, target: Target) -> Result<(), WaitError> {
        let Live::Resolved(observation, _) = self.original(id, target)? else {
            return Err(WaitError::State);
        };
        if observation.remaining() != 0 {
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
        self.recycle(id.slot);
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/sign/tock.rs"]
mod tests;
