//! Weak branch discovery for one original queue generation.
use super::{Permit, State};
use crate::{
    basis::pend::{HoldingAccess, WeakGrant},
    utils::{identity::treaty::Slot, index::slots::Entry},
};

/// Independent capacity for a queue with more than four root/derived branches.
/// It does not supply Pend records or make a branch retain an external holder.
pub struct QueueGrants<const G: usize>(pub(super) [Entry<WeakGrant<Permit>>; G]);

impl<const G: usize> QueueGrants<G> {
    pub const fn new() -> Self {
        const {
            assert!(G != 0 && G - 1 <= u32::MAX as usize);
        }
        Self([const { Entry::EMPTY }; G])
    }
}

impl<const G: usize> Default for QueueGrants<G> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> State<N> {
    pub(super) fn record_grant(&mut self, holding: HoldingAccess<Permit>) {
        let slot = self.grants.vacant().expect("prepaid grant");
        self.grants.insert(slot, WeakGrant::new(holding));
        self.grant_count += 1;
    }

    /// Advance past one physical position, even on a hole or a later Busy.
    pub(super) fn grant_candidate(&mut self) -> Option<(Slot, WeakGrant<Permit>)> {
        if self.grant_count == 0 {
            return None;
        }
        let slot = Slot::new(self.grant_scan).expect("representable grant position");
        self.grant_scan = (self.grant_scan + 1) % self.grants.capacity();
        Some((slot, *self.grants.at(slot)?))
    }
}
