//! Exact Tock identity, generation reuse and original bounded service cursors.
use super::{SignId, Slot, Timing, TockId, Tocks, WaitError, WaitSetId};
use core::{num::NonZeroU64, ptr};

impl<Target: Copy + Eq, const CAPACITY: usize> Tocks<Target, CAPACITY> {
    pub(super) fn id(&self, slot: usize) -> TockId {
        TockId {
            owner: self.owner.expect("active observation owner"),
            slot,
            generation: self.records[slot].generation,
        }
    }

    pub(super) fn allocate(&mut self, owner: WaitSetId) -> Result<usize, WaitError> {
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

    pub(super) fn recycle(&mut self, slot: usize) {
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
