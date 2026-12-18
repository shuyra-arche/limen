//! Local directed edges, gate and bounded propagation. The producer
//! supplies an admitted parent. This module knows no delivery policy.

mod index;
pub use index::EdgeMaterial;
use index::Index;
mod revocation;
pub(crate) use revocation::Discovery;
pub use revocation::SweepProgress;
pub(crate) use revocation::UseTarget;
pub(crate) use revocation::{PreparedUse, RegisteredUse, Registration};
#[cfg(test)]
#[path = "../../../../tests/basis/pend/branch.rs"]
mod tests;

#[cfg(test)]
use super::{BranchRevoker, CHAIN_TURNS, DeliveryMode, HoldingAccess, PendPool};
use super::{Error, PendId, PendLocator, dependency::NodeAccess};
use crate::utils::sync::treaty::TurnAccess;
#[cfg(test)]
use crate::utils::sync::treaty::{TurnMode, TurnWorkspace};

/// Maximum number of branch records in an admission chain.
pub(crate) const MAX_DEPTH: usize = 4;
const CHILDREN: usize = 4;
const USES: usize = 4;

/// The parent's index retains this dependency until reclamation or
/// handoff to the detached count. The child's ancestry never changes.
pub(super) struct Parent {
    pub(super) branch: PendLocator,
    pub(super) ordinal: u64,
}

impl Parent {
    pub(super) fn locator(&self, indexed: bool) -> ParentLocator {
        ParentLocator {
            branch: self.branch,
            ordinal: self.ordinal,
            indexed,
        }
    }
}

/// Discovery and revalidation of an exact parent relation. Copying it
/// never adds a retained child or a storage reference.
#[derive(Clone, Copy)]
pub(super) struct ParentLocator {
    pub(super) branch: PendLocator,
    pub(super) ordinal: u64,
    pub(super) indexed: bool,
}

impl ParentLocator {
    pub(super) fn check_reclaim(
        self,
        held: &mut TurnAccess<'_>,
        target: PendLocator,
    ) -> Result<(), Error> {
        if self.indexed {
            self.branch.check_edge_supply(held, 0)?;
        }
        let mut parent = self.branch.get(held)?;
        match (self.indexed, parent.children().lookup(self.ordinal)) {
            (true, Some((child, _))) if child == target => Ok(()),
            (false, None) if parent.state.branch.detached_children != 0 => Ok(()),
            _ => Err(Error::Receiver),
        }
    }

    pub(super) fn finish_reclaim(self, held: &mut TurnAccess<'_>) {
        let mut parent = self.branch.get(held).expect("checked parent");
        if self.indexed {
            parent
                .children()
                .remove(self.ordinal)
                .expect("checked original child edge")
                .release(held);
        } else {
            parent.state.branch.detached_children -= 1;
        }
    }
}

pub(super) struct Branch {
    open: bool,
    // Discovery can stop before the retained upstream dependency settles.
    pub(super) parent_indexed: bool,
    // Only children no longer in the index can contribute here. Detachment
    // requires a closed gate, so this count cannot exceed CHILDREN.
    detached_children: u8,
    children: Index<PendLocator, CHILDREN>,
    uses: Index<UseTarget, USES>,
    schedule: revocation::Schedule,
}

impl Branch {
    pub(super) fn new(parent_indexed: bool) -> Self {
        Self {
            parent_indexed,
            open: true,
            detached_children: 0,
            children: Index::new(),
            uses: Index::new(),
            schedule: revocation::Schedule::NEW,
        }
    }
    pub(super) fn check_open(&self) -> Result<(), Error> {
        if self.open {
            Ok(())
        } else {
            Err(Error::Revoked)
        }
    }
    pub(super) fn close(&mut self) {
        self.open = false
    }
    /// Handed-off uses still count until their owners unregister them.
    fn edges_settled(&self) -> bool {
        self.children.is_empty() && self.uses.is_empty()
    }

    pub(super) fn can_reclaim(&self) -> bool {
        self.edges_settled() && self.detached_children == 0
    }
}

impl NodeAccess<'_> {
    fn children(&mut self) -> &mut Index<PendLocator, CHILDREN> {
        &mut self.state.branch.children
    }

    fn uses(&mut self) -> &mut Index<UseTarget, USES> {
        &mut self.state.branch.uses
    }
}

impl Parent {
    /// The child needs its exact ancestry at publication. Only the matching
    /// one-shot continuation may install the reverse edge in this Turn.
    pub(super) fn prepare(
        branch: PendLocator,
        held: &mut TurnAccess<'_>,
    ) -> Result<(Self, impl FnOnce(&mut TurnAccess<'_>, PendLocator) + use<>), Error> {
        let ordinal = branch.get(held)?.children().next_ordinal(0)?;
        branch.check_edge_supply(held, 1)?;
        Ok((
            Self { branch, ordinal },
            move |held: &mut TurnAccess<'_>, child| {
                index::Edge {
                    ordinal,
                    value: child,
                }
                .publish(held, branch, |parent| &mut parent.children);
            },
        ))
    }
}

/// Exact locator for an admitted revocation. Recovered from the original
/// branch record, it can advance settlement without fresh revoke authority.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Sweep(pub(super) PendLocator);

impl core::fmt::Debug for Sweep {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("Sweep").field(&self.pend_id()).finish()
    }
}

impl Sweep {
    pub fn pend_id(&self) -> PendId {
        self.0.id()
    }
}
