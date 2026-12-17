//! Each externally appointed branch occupies one prepaid position until its
//! exact generation is known to be exhausted or revoked.
use core::cmp::Ordering;

use super::SignPermit;
use crate::{
    basis::pend::{HoldingAccess, PendId, WeakGrant},
    utils::index::{
        Link, Tree,
        slots::{Entry, Slots},
    },
};

type Grant = WeakGrant<SignPermit>;

/// Permanent storage for the Tick's independent founding and derived branches.
pub struct TickGrants<const G: usize> {
    entries: [Entry<Grant>; G],
    links: [Link; G],
}

impl<const G: usize> TickGrants<G> {
    pub const fn new() -> Self {
        Self {
            entries: [const { Entry::EMPTY }; G],
            links: [Link::EMPTY; G],
        }
    }

    pub(super) fn index(&'static mut self) -> GrantIndex {
        GrantIndex {
            entries: Slots::new(&mut self.entries),
            tree: Tree::new(&mut self.links),
            after: None,
        }
    }
}

impl<const G: usize> Default for TickGrants<G> {
    fn default() -> Self {
        Self::new()
    }
}

pub(super) struct GrantIndex {
    entries: Slots<Grant>,
    tree: Tree,
    after: Option<PendId>,
}

impl GrantIndex {
    pub(super) fn has_capacity(&self) -> bool {
        self.entries.vacant().is_some()
    }

    pub(super) fn len(&self) -> usize {
        self.tree.len()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.tree.is_empty()
    }

    /// The caller has reserved grant capacity and just published a distinct
    /// branch under the same Tick Turn.
    pub(super) fn track(&mut self, holding: HoldingAccess<SignPermit>) {
        let grant = WeakGrant::new(holding);
        let insert = self
            .tree
            .prepare(|s| grant.id().cmp(&self.entries[s].id()))
            .expect("distinct grant generation");
        let slot = self.entries.vacant().expect("prepaid grant position");
        self.entries.insert(slot, grant);
        self.tree.insert(slot, insert);
    }

    /// Start strictly beyond the last examined identity, even if another
    /// collector just removed it. Wrap at the end of the current key range.
    pub(super) fn candidate(&mut self) -> Option<Grant> {
        let next = self.after.and_then(|cursor| {
            self.tree.lower_bound(|s| {
                if cursor < self.entries[s].id() {
                    Ordering::Less
                } else {
                    Ordering::Greater
                }
            })
        });
        let slot = next.or_else(|| self.tree.first())?;
        let grant = self.entries[slot];
        self.after = Some(grant.id());
        Some(grant)
    }

    pub(super) fn remove(&mut self, original: Grant) -> bool {
        let Some(slot) = self.tree.find(|s| original.id().cmp(&self.entries[s].id())) else {
            return false;
        };
        if self.entries[slot] != original {
            return false;
        }
        self.tree.remove(slot);
        self.entries.remove(slot);
        true
    }
}
