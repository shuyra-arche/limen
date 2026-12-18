//! Each externally appointed branch occupies one prepaid position until its
//! exact generation is known to be exhausted or revoked.
use super::{Grants, SignPermit};
use crate::{
    basis::pend::{HoldingAccess, WeakGrant},
    utils::index::slots::OrderedSupply,
};

pub(super) type Grant = WeakGrant<SignPermit>;

/// Permanent storage for the Tick's independent founding and derived branches.
pub type TickGrants<const G: usize> = OrderedSupply<Grant, G>;

impl Grants {
    /// The caller has reserved grant capacity and just published a distinct
    /// branch under the same Tick Turn.
    pub(super) fn track(&mut self, holding: HoldingAccess<SignPermit>) {
        let grant = WeakGrant::new(holding);
        let insert = self
            .index
            .prepare(|other| grant.id().cmp(&other.id()))
            .expect("distinct grant generation");
        let slot = self
            .index
            .records()
            .vacant()
            .expect("prepaid grant position");
        self.index.insert(slot, insert, grant);
    }

    /// Start strictly beyond the last examined identity, even if another
    /// collector just removed it. Wrap at the end of the current key range.
    pub(super) fn candidate(&mut self) -> Option<Grant> {
        let grant = *self
            .index
            .following(|other| self.after.is_some_and(|id| other.id() <= id))
            .map(|slot| &self.index.records()[slot])
            .or_else(|| self.index.first())?;
        self.after = Some(grant.id());
        Some(grant)
    }

    pub(super) fn remove(&mut self, original: Grant) -> bool {
        let Some(slot) = self.index.find(|other| original.id().cmp(&other.id())) else {
            return false;
        };
        if self.index.records()[slot] != original {
            return false;
        }
        self.index.remove(slot);
        true
    }
}
