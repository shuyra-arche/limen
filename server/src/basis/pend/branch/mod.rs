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
use super::{Error, PendId, PendLocator, dependency::NodeAccess, reference::PendRef};
use crate::utils::sync::treaty::TurnAccess;
#[cfg(test)]
use crate::utils::sync::treaty::{TurnMode, TurnWorkspace};

/// Maximum number of branch records in an admission chain.
pub(crate) const MAX_DEPTH: usize = 4;
const CHILDREN: usize = 4;
const USES: usize = 4;

/// A child owns this reference until its original parent relation settles,
/// even after revocation has detached the parent's discovery edge.
pub(super) struct Parent {
    pub(super) reference: PendRef,
    pub(super) ordinal: u64,
}

impl Parent {
    pub(super) fn locator(&self, indexed: bool) -> ParentLocator {
        ParentLocator {
            branch: self.reference.locator(),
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
        if parent.state.branch.retained_children == 0
            || parent.children().contains(self.ordinal, target) != self.indexed
        {
            return Err(Error::Receiver);
        }
        Ok(())
    }

    pub(super) fn finish_reclaim(self, held: &mut TurnAccess<'_>, target: PendLocator) {
        let mut parent = self.branch.get(held).expect("checked parent");
        let removed = self.indexed.then(|| {
            parent
                .children()
                .remove_exact(self.ordinal, target)
                .expect("checked original child edge")
        });
        parent.state.branch.retained_children -= 1;
        if let Some(removed) = removed {
            removed.release(held);
        }
    }
}

enum Gate {
    Opened,
    Closed,
}

impl Gate {
    fn check_open(&self) -> Result<(), Error> {
        match self {
            Self::Opened => Ok(()),
            Self::Closed => Err(Error::Revoked),
        }
    }
}

pub(super) struct Branch {
    gate: Gate,
    // Discovery can stop before the retained upstream dependency settles.
    pub(super) parent_indexed: bool,
    // A parent cannot acquire new children after detaching a shut edge.
    // Live plus detached children therefore never exceed CHILDREN.
    retained_children: u8,
    children: Index<PendLocator, CHILDREN>,
    uses: Index<UseTarget, USES>,
    schedule: revocation::Schedule,
}

impl Branch {
    pub(super) fn new(parent_indexed: bool) -> Self {
        Self {
            parent_indexed,
            gate: Gate::Opened,
            retained_children: 0,
            children: Index::new(),
            uses: Index::new(),
            schedule: revocation::Schedule::NEW,
        }
    }
    pub(super) fn check_open(&self) -> Result<(), Error> {
        self.gate.check_open()
    }
    pub(super) fn close(&mut self) {
        self.gate = Gate::Closed
    }
    /// Handed-off uses still count until their owners unregister them.
    fn edges_settled(&self) -> bool {
        self.children.is_empty() && self.uses.is_empty()
    }

    pub(super) fn can_reclaim(&self) -> bool {
        self.edges_settled() && self.retained_children == 0
    }
}

impl NodeAccess<'_> {
    fn children(&mut self) -> index::Access<'_, PendLocator, CHILDREN> {
        self.state.branch.children.access()
    }

    fn uses(&mut self) -> index::Access<'_, UseTarget, USES> {
        self.state.branch.uses.access()
    }
}

/// The in-turn index reservation is consumed immediately after publication.
pub(super) struct Child {
    parent: PendLocator,
    index: index::Position,
}

impl Child {
    pub(super) fn prepare(
        parent: PendLocator,
        held: &mut TurnAccess<'_>,
    ) -> Result<(Parent, Self), Error> {
        let index = parent.get(held)?.children().prepare()?;
        parent.check_edge_supply(held, 1)?;
        let edge = Parent {
            reference: PendRef::retain(parent, held)?,
            ordinal: index.ordinal,
        };
        Ok((edge, Self { parent, index }))
    }

    pub(super) fn attach(self, held: &mut TurnAccess<'_>, child: PendLocator) {
        let Self { parent, index } = self;
        let pool = parent.edge_pool();
        // The child record is published only after checking the actual edge
        // supply. Its typed record pool cannot consume an EdgeMaterial slot.
        let material = pool
            .occupy_value_held(held, EdgeMaterial::new(&index, child))
            .ok()
            .expect("checked child supply in the same Turn");
        let mut original = parent.get(held).expect("checked parent");
        original.children().insert(index, child, material);
        original.state.branch.retained_children += 1;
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
