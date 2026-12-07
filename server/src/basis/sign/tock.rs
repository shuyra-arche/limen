//! A wait set owns the decision, outstanding members and exact retirement.

use core::num::NonZeroU64;
use core::ptr;

use super::{SignId, deadlines::DeadlineId};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct WaitSetId(pub(crate) usize);

/// A single decision in its resident wait set.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct TockId {
    owner: WaitSetId,
    slot: usize,
    pub(super) generation: NonZeroU64,
}

impl TockId {
    pub(crate) fn slot(self) -> usize {
        self.slot
    }

    pub(crate) fn owner(self) -> WaitSetId {
        self.owner
    }
}

/// The unique result of a direct source wait.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WaitOutcome {
    /// The original source condition was eligible at resolution.
    Event,
    TimedOut,
    SourceShut,
    Cancelled,
}

/// The first result of a wait and the input position of its winning source.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WaitResult {
    pub outcome: WaitOutcome,
    pub source: Option<u8>,
}

/// The source position is not a deadline member or an arbitrary byte.
#[derive(Clone, Copy)]
pub(crate) struct SourceIndex(u8);

impl SourceIndex {
    fn new(index: u8) -> Result<Self, WaitError> {
        if index < DEADLINE_MEMBER {
            Ok(Self(index))
        } else {
            Err(WaitError::State)
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Cancellation {
    Source(SourceIndex),
    Target,
}

/// The one stored decision. The outward result is a projection, not a
/// separately mutable outcome/source pair.
#[derive(Clone, Copy)]
pub(crate) enum Decision {
    Event { source: SourceIndex },
    SourceShut { source: SourceIndex },
    TimedOut,
    Cancelled(Cancellation),
}

impl Decision {
    pub(crate) fn from_source(index: u8, outcome: WaitOutcome) -> Result<Self, WaitError> {
        let source = SourceIndex::new(index)?;
        match outcome {
            WaitOutcome::Event => Ok(Self::Event { source }),
            WaitOutcome::SourceShut => Ok(Self::SourceShut { source }),
            WaitOutcome::Cancelled => Ok(Self::Cancelled(Cancellation::Source(source))),
            WaitOutcome::TimedOut => Err(WaitError::State),
        }
    }

    pub(crate) fn result(self) -> WaitResult {
        let (outcome, source) = match self {
            Self::Event { source } => (WaitOutcome::Event, Some(source.0)),
            Self::SourceShut { source } => (WaitOutcome::SourceShut, Some(source.0)),
            Self::TimedOut => (WaitOutcome::TimedOut, None),
            Self::Cancelled(Cancellation::Source(source)) => {
                (WaitOutcome::Cancelled, Some(source.0))
            }
            Self::Cancelled(Cancellation::Target) => (WaitOutcome::Cancelled, None),
        };
        WaitResult { outcome, source }
    }
}

pub(crate) const DEADLINE_MEMBER: u8 = 32;

#[derive(Clone, Copy, Eq, PartialEq)]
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

/// The original finite comparison in its clock owner's shared deadline index.
/// A Tock keeps this registration until the index has released the exact entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ObservationDeadline {
    pub(crate) sign: SignId,
    pub(crate) registration: DeadlineId,
    pub(crate) count: u64,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Timing {
    Untimed,
    Registered(ObservationDeadline),
    /// The original index is clean. The clock still services this wait until
    /// the destination accepts the winner after its machine leave.
    Cleared(SignId),
}

#[derive(Clone, Copy)]
struct Wait<Target> {
    target: Target,
    timing: Timing,
    remaining: u64,
}

#[derive(Clone, Copy)]
enum Slot<Target> {
    Vacant { next: Option<usize> },
    Armed(Wait<Target>),
    Resolved(Wait<Target>, Decision),
    Retired,
}

pub(super) struct Record<Target> {
    pub(super) generation: NonZeroU64,
    slot: Slot<Target>,
}

pub(crate) struct Tocks<Target, const CAPACITY: usize> {
    owner: Option<WaitSetId>,
    pub(super) records: [Record<Target>; CAPACITY],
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

    fn id(&self, slot: usize) -> TockId {
        TockId {
            owner: self.owner.expect("active observation owner"),
            slot,
            generation: self.records[slot].generation,
        }
    }

    fn allocate(&mut self, owner: WaitSetId) -> Result<usize, WaitError> {
        if self.owner.is_some_and(|original| original != owner) {
            return Err(WaitError::Gone);
        }
        let slot = match self.free {
            Some(slot) => {
                let Slot::Vacant { next } = self.records[slot].slot else {
                    unreachable!("free Tock");
                };
                self.free = next;
                slot
            }
            None if self.unused < CAPACITY => {
                let slot = self.unused;
                self.unused += 1;
                slot
            }
            None if CAPACITY != 0 && !self.has_waits() => {
                return Err(WaitError::IdentityExhausted);
            }
            None => return Err(WaitError::Capacity),
        };
        self.owner = Some(owner);
        Ok(slot)
    }

    pub(crate) fn arm(&mut self, owner: WaitSetId, target: Target) -> Result<TockId, WaitError> {
        let slot = self.allocate(owner)?;
        self.records[slot].slot = Slot::Armed(Wait {
            target,
            timing: Timing::Untimed,
            remaining: 0,
        });
        self.armed += 1;
        Ok(self.id(slot))
    }

    pub(crate) fn bind_members(&mut self, id: TockId, target: Target, count: u8) {
        let Ok(Slot::Armed(mut original)) = self.original(id, target) else {
            unreachable!("new Tock");
        };
        assert!(count > 0 && count <= DEADLINE_MEMBER);
        assert_eq!(original.remaining & ((1_u64 << DEADLINE_MEMBER) - 1), 0);
        original.remaining |= (1_u64 << count) - 1;
        self.records[id.slot].slot = Slot::Armed(original);
    }

    pub(crate) fn includes(&self, member: Member, target: Target) -> Result<bool, WaitError> {
        if member.index > DEADLINE_MEMBER {
            return Err(WaitError::Gone);
        }
        let original = match self.original(member.wait, target)? {
            Slot::Armed(original) | Slot::Resolved(original, _) => original,
            _ => unreachable!("original Tock"),
        };
        Ok(original.remaining & (1 << member.index) != 0)
    }

    pub(crate) fn release_member(&mut self, member: Member, target: Target) {
        // Only the exact deadline cleanup operation can return its bit.
        assert!(member.index < DEADLINE_MEMBER);
        assert_eq!(self.includes(member, target), Ok(true));
        let Slot::Resolved(mut original, result) = self.records[member.wait.slot].slot else {
            unreachable!("member retires only after selection");
        };
        original.remaining &= !(1 << member.index);
        self.records[member.wait.slot].slot = Slot::Resolved(original, result);
    }

    pub(crate) fn decision(
        &self,
        id: TockId,
        target: Target,
    ) -> Result<Option<(WaitResult, bool)>, WaitError> {
        match self.original(id, target)? {
            Slot::Armed(_) => Ok(None),
            Slot::Resolved(original, decision) => {
                Ok(Some((decision.result(), original.remaining == 0)))
            }
            _ => unreachable!("original Tock"),
        }
    }

    pub(crate) fn select_member(
        &mut self,
        member: Member,
        target: Target,
        outcome: WaitOutcome,
    ) -> Result<(), WaitError> {
        let decision = Decision::from_source(member.index, outcome)?;
        if !self.includes(member, target)? {
            return Err(WaitError::Gone);
        }
        if let Slot::Armed(original) = self.records[member.wait.slot].slot {
            self.resolve(member.wait.slot, original, decision);
        }
        Ok(())
    }

    pub(crate) fn active(&mut self, clock: Option<SignId>) -> Option<(TockId, Target)> {
        if self.armed + self.resolved == 0 {
            return None;
        }
        // The plain dispatcher can service untimed waits while the bound clock
        // visits every slot independently, even with alternating one-slot budgets.
        let cursor = match clock {
            Some(sign) if self.clock().is_some_and(|owner| owner != sign) => return None,
            Some(_) => &mut self.clock_cursor,
            None => &mut self.plain_cursor,
        };
        let slot = *cursor;
        *cursor = if slot + 1 == self.unused { 0 } else { slot + 1 };
        match self.records[slot].slot {
            Slot::Armed(wait) | Slot::Resolved(wait, _)
                if clock.is_some() || wait.timing == Timing::Untimed =>
            {
                Some((self.id(slot), wait.target))
            }
            _ => None,
        }
    }

    fn original(&self, id: TockId, target: Target) -> Result<Slot<Target>, WaitError> {
        let record = self.records.get(id.slot).ok_or(WaitError::Gone)?;
        if Some(id.owner()) != self.owner || id.generation != record.generation {
            return Err(WaitError::Gone);
        }
        match record.slot {
            Slot::Armed(original) | Slot::Resolved(original, _) if target == original.target => {
                Ok(record.slot)
            }
            _ => Err(WaitError::Gone),
        }
    }

    /// Validate the original live registration before committing its Unit's End.
    pub(crate) fn check_wait(&self, id: TockId, target: Target) -> Result<(), WaitError> {
        self.original(id, target).map(|_| ())
    }

    pub(crate) fn clock(&self) -> Option<SignId> {
        self.clock.map(|(sign, _)| sign)
    }

    /// Attach the index registration before the joint Arm releases its Turns.
    pub(crate) fn bind_deadline(
        &mut self,
        id: TockId,
        target: Target,
        deadline: ObservationDeadline,
    ) -> Result<(), WaitError> {
        let Slot::Armed(mut observation) = self.original(id, target)? else {
            return Err(WaitError::State);
        };
        if observation.timing != Timing::Untimed {
            return Err(WaitError::State);
        }
        if self.clock().is_some_and(|sign| sign != deadline.sign) {
            return Err(WaitError::Gone);
        }
        let (_, registrations) = self.clock.get_or_insert((deadline.sign, 0));
        *registrations += 1;
        observation.timing = Timing::Registered(deadline);
        assert_eq!(observation.remaining & (1_u64 << DEADLINE_MEMBER), 0);
        observation.remaining |= 1_u64 << DEADLINE_MEMBER;
        self.records[id.slot].slot = Slot::Armed(observation);
        Ok(())
    }

    pub(crate) fn use_target(&self, wait: TockId) -> crate::basis::pend::UseTarget {
        assert_eq!(self.owner, Some(wait.owner));
        let record = &self.records[wait.slot];
        assert_eq!(record.generation, wait.generation);
        assert!(matches!(record.slot, Slot::Armed(_) | Slot::Resolved(..)));
        crate::basis::pend::UseTarget::new::<TockId>(
            ptr::from_ref(self).addr(),
            NonZeroU64::MIN,
            wait.slot,
            wait.generation,
        )
    }

    fn timing(&self, id: TockId, target: Target) -> Result<Timing, WaitError> {
        match self.original(id, target)? {
            Slot::Armed(observation) | Slot::Resolved(observation, _) => Ok(observation.timing),
            _ => unreachable!("original live Tock"),
        }
    }

    pub(crate) fn deadline(
        &self,
        id: TockId,
        target: Target,
    ) -> Result<Option<ObservationDeadline>, WaitError> {
        Ok(match self.timing(id, target)? {
            Timing::Registered(deadline) => Some(deadline),
            Timing::Untimed | Timing::Cleared(_) => None,
        })
    }

    pub(crate) fn service_clock(
        &self,
        id: TockId,
        target: Target,
    ) -> Result<Option<SignId>, WaitError> {
        Ok(match self.timing(id, target)? {
            Timing::Registered(deadline) => Some(deadline.sign),
            Timing::Cleared(sign) => Some(sign),
            Timing::Untimed => None,
        })
    }

    /// The caller supplies the Due index entry and fresh trustworthy lower
    /// bound from that same Sign's clock, under both original owners' Turns.
    pub(crate) fn expire(
        &mut self,
        id: TockId,
        target: Target,
        deadline: ObservationDeadline,
        lower: u64,
    ) -> Result<WaitOutcome, WaitError> {
        if self.deadline(id, target)? != Some(deadline) {
            return Err(WaitError::Gone);
        }
        if lower < deadline.count {
            return Err(WaitError::State);
        }
        match self.original(id, target)? {
            Slot::Armed(observation) => {
                self.resolve(id.slot, observation, Decision::TimedOut);
                Ok(WaitOutcome::TimedOut)
            }
            Slot::Resolved(_, decision) => Ok(decision.result().outcome),
            _ => unreachable!("original live Tock"),
        }
    }

    /// The caller withdrew this exact heap or Due registration under the
    /// same protection. The unique winner remains pending Room settlement.
    pub(crate) fn clear_deadline(
        &mut self,
        id: TockId,
        target: Target,
        deadline: ObservationDeadline,
    ) -> Result<(), WaitError> {
        let Slot::Resolved(mut observation, outcome) = self.original(id, target)? else {
            return Err(WaitError::State);
        };
        if observation.timing != Timing::Registered(deadline) {
            return Err(WaitError::Gone);
        }
        observation.timing = Timing::Cleared(deadline.sign);
        assert_ne!(observation.remaining & (1_u64 << DEADLINE_MEMBER), 0);
        observation.remaining &= !(1_u64 << DEADLINE_MEMBER);
        self.records[id.slot].slot = Slot::Resolved(observation, outcome);
        Ok(())
    }

    /// Roll back a private arm before the enclosing joint transition publishes.
    pub(crate) fn unarm(&mut self, id: TockId, target: Target) -> Result<(), WaitError> {
        if !matches!(
            self.original(id, target)?,
            Slot::Armed(Wait {
                timing: Timing::Untimed,
                remaining: 0,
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

    fn resolve(&mut self, slot: usize, observation: Wait<Target>, decision: Decision) {
        self.records[slot].slot = Slot::Resolved(observation, decision);
        self.armed -= 1;
        self.resolved += 1;
    }

    /// The caller holds the exact Unit or admission cancellation evidence.
    pub(crate) fn cancel(&mut self, id: TockId, target: Target) -> Result<WaitOutcome, WaitError> {
        match self.original(id, target)? {
            Slot::Armed(observation) => {
                self.resolve(
                    id.slot,
                    observation,
                    Decision::Cancelled(Cancellation::Target),
                );
                Ok(WaitOutcome::Cancelled)
            }
            Slot::Resolved(_, decision) => Ok(decision.result().outcome),
            _ => unreachable!("original live Tock"),
        }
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
        let Slot::Resolved(observation, _) = self.original(id, target)? else {
            return Err(WaitError::State);
        };
        if observation.remaining != 0 {
            return Err(WaitError::State);
        }
        match observation.timing {
            Timing::Untimed => {}
            Timing::Registered(_) => return Err(WaitError::State),
            Timing::Cleared(original) => {
                let (clock, waits) = self.clock.as_mut().expect("original finite wait");
                assert_eq!(*clock, original);
                *waits -= 1;
                if *waits == 0 {
                    self.clock = None;
                }
            }
        }
        self.resolved -= 1;
        self.recycle(id.slot);
        Ok(())
    }

    fn recycle(&mut self, slot: usize) {
        let record = &mut self.records[slot];
        record.slot = if let Some(generation) = record.generation.checked_add(1) {
            record.generation = generation;
            Slot::Vacant {
                next: self.free.replace(slot),
            }
        } else {
            Slot::Retired
        };
        self.clear_owner();
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/sign/tock.rs"]
mod tests;
