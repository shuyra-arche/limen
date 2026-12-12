//! Each externally appointed branch occupies one prepaid position until its
//! exact generation is known to be exhausted or revoked.
use core::cmp::Ordering;

use super::SignPermit;
use crate::{
    basis::pend::{HoldingAccess, PendId, WeakGrant},
    utils::{
        identity::treaty::Slot,
        index::{Link, Tree},
    },
};

type Grant = WeakGrant<SignPermit>;

enum Entry {
    Free(Option<Slot>),
    Grant(Grant),
}

/// Permanent storage for the Tick's independent founding and derived branches.
pub struct TickGrants<const G: usize> {
    entries: [Entry; G],
    links: [Link; G],
}

impl<const G: usize> TickGrants<G> {
    pub const fn new() -> Self {
        Self {
            entries: [const { Entry::Free(None) }; G],
            links: [Link::EMPTY; G],
        }
    }

    pub(super) fn index(&'static mut self) -> GrantIndex {
        let mut free = None;
        for (i, entry) in self.entries.iter_mut().enumerate().rev() {
            *entry = Entry::Free(free);
            free = Some(Slot::new(i).expect("representable grant position"));
        }
        GrantIndex {
            entries: &mut self.entries,
            tree: Tree::new(&mut self.links),
            free,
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
    entries: &'static mut [Entry],
    tree: Tree,
    free: Option<Slot>,
    after: Option<PendId>,
}

impl GrantIndex {
    fn grant(&self, slot: Slot) -> Grant {
        match self.entries[slot.index()] {
            Entry::Grant(grant) => grant,
            Entry::Free(_) => unreachable!("indexed grant"),
        }
    }

    pub(super) fn has_capacity(&self) -> bool {
        self.free.is_some()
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
            .prepare(|s| grant.id().cmp(&self.grant(s).id()))
            .expect("distinct grant generation");
        let slot = self.free.expect("prepaid grant position");
        let Entry::Free(next) = self.entries[slot.index()] else {
            unreachable!("free grant position")
        };
        self.free = next;
        self.entries[slot.index()] = Entry::Grant(grant);
        self.tree.insert(slot, insert);
    }

    /// Start strictly beyond the last examined identity, even if another
    /// collector just removed it. Wrap at the end of the current key range.
    pub(super) fn candidate(&mut self) -> Option<Grant> {
        let next = self.after.and_then(|cursor| {
            self.tree.lower_bound(|s| {
                if cursor < self.grant(s).id() {
                    Ordering::Less
                } else {
                    Ordering::Greater
                }
            })
        });
        let slot = next.or_else(|| self.tree.first())?;
        let grant = self.grant(slot);
        self.after = Some(grant.id());
        Some(grant)
    }

    pub(super) fn remove(&mut self, original: Grant) -> bool {
        let Some(slot) = self.tree.find(|s| original.id().cmp(&self.grant(s).id())) else {
            return false;
        };
        if self.grant(slot) != original {
            return false;
        }
        self.tree.remove(slot);
        self.entries[slot.index()] = Entry::Free(self.free);
        self.free = Some(slot);
        true
    }
}
