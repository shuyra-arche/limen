//! Bounded service cursors and original Pend targets.
use super::{SignId, Timing, TockId, Tocks};
use core::{num::NonZeroU64, ptr};

impl<Target: Copy + Eq, const CAPACITY: usize> Tocks<Target, CAPACITY> {
    pub(crate) fn active(&mut self, clock: Option<SignId>) -> Option<(TockId, Target)> {
        if !self.has_waits() {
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
        // A larger unused quota must not delay a single live wait. A
        // previously issued hole still consumes one unit of inspection.
        *cursor = if self.records.issued_at(slot + 1) {
            slot + 1
        } else {
            0
        };
        let (key, live) = self.records.published_at(slot)?;
        let wait = live.wait();
        if clock.is_none() && wait.timing != Timing::Untimed {
            return None;
        }
        let owner = self.owner.expect("active observation owner");
        Some((TockId(key.in_scope(owner)), wait.target))
    }

    pub(crate) fn use_target(&self, wait: TockId) -> crate::basis::pend::UseTarget {
        assert_eq!(self.owner, Some(wait.owner()));
        assert!(self.records.get(wait.0.local()).is_some());
        crate::basis::pend::UseTarget::new::<TockId>(
            ptr::from_ref(self).addr(),
            NonZeroU64::MIN,
            wait.slot(),
            wait.0.generation(),
        )
    }
}
