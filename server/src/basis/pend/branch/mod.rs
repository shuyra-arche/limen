//! Branch admission, immutable ancestry, and indexed revocation work.

mod index;
use index::Index;
mod revocation;
pub(crate) use revocation::Discovery;
pub(crate) use revocation::PreparedUse;
pub(crate) use revocation::Registration;
pub(crate) use revocation::UseTarget;
mod observation;
pub use observation::ShutPermit;
pub(crate) use observation::{ShutBranch, ShutObservation};
pub use revocation::SweepProgress;
#[cfg(test)]
#[path = "../../../../tests/basis/pend/branch.rs"]
mod tests;

use crate::metal::sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace};

use super::{
    Error,
    record::{Admission, PendId, PendLocator},
};
#[cfg(test)]
use super::{holding::DeliveryMode, record::DirectSlot};
use super::{
    holding::{HeldPend, HoldingAccess, Installation},
    record::RecordStorage,
};

/// Maximum number of branch records in an admission chain.
pub(crate) const MAX_DEPTH: usize = 4;
/// A full authorization path includes each Pend record and its publishing Origin.
pub(crate) const CHAIN_TURNS: usize = MAX_DEPTH + 1;

const CHILDREN: usize = 4;

#[derive(Clone, Copy)]
pub(super) struct Parent {
    branch: BranchLocator,
    indexed: bool,
}

impl Parent {
    pub(super) fn check_reclaim(
        self,
        held: &mut TurnAccess<'_>,
        target: BranchLocator,
    ) -> Result<(), Error> {
        let parent = self.branch.get(held)?;
        if parent.retained_children == 0 || parent.children.has(target) != self.indexed {
            return Err(Error::Receiver);
        }
        Ok(())
    }

    pub(super) fn finish_reclaim(self, held: &mut TurnAccess<'_>, target: BranchLocator) {
        let parent = self.branch.get(held).expect("checked parent");
        if self.indexed {
            assert!(parent.children.remove(target));
        }
        parent.retained_children -= 1;
    }
}

#[derive(Clone, Copy)]
enum Ancestry {
    Private,
    Origin(super::Origin),
    Derived(Parent),
}

pub(super) struct Branch {
    admission: Admission,
    ancestry: Ancestry,
    retained_children: usize,
    children: Index<BranchLocator, CHILDREN>,
    child_after: u64,
    uses: Index<UseTarget, 4>,
    use_after: u64,
    schedule: revocation::Schedule,
}

impl Branch {
    pub(super) const OPEN: Self = Self {
        admission: Admission::Open,
        ancestry: Ancestry::Private,
        retained_children: 0,
        children: Index::new(),
        child_after: 0,
        uses: Index::new(),
        use_after: 0,
        schedule: revocation::Schedule::NEW,
    };

    pub(super) fn check_open(&self) -> Result<(), Error> {
        self.admission.check_open()
    }

    pub(super) fn with_parent(parent: Option<BranchLocator>) -> Self {
        Self {
            ancestry: parent.map_or(Ancestry::Private, |branch| {
                Ancestry::Derived(Parent {
                    branch,
                    indexed: true,
                })
            }),
            ..Self::OPEN
        }
    }

    pub(super) fn parent(&self) -> Option<BranchLocator> {
        self.retirement_parent().map(|parent| parent.branch)
    }

    pub(super) fn depth(&self) -> u8 {
        self.parent().map_or(1, |parent| parent.depth() + 1)
    }

    pub(super) fn can_reclaim(&self) -> bool {
        self.retained_children == 0 && self.is_settled()
    }

    pub(super) fn retirement_parent(&self) -> Option<Parent> {
        match self.ancestry {
            Ancestry::Derived(parent) => Some(parent),
            _ => None,
        }
    }

    pub(super) fn origin(&self) -> Option<super::Origin> {
        match self.ancestry {
            Ancestry::Origin(origin) => Some(origin),
            _ => None,
        }
    }

    pub(super) fn attach_origin(&mut self, origin: super::Origin) {
        assert!(matches!(self.ancestry, Ancestry::Private));
        self.ancestry = Ancestry::Origin(origin);
    }

    pub(super) fn detached_parent(&self) -> Option<BranchLocator> {
        let parent = self.retirement_parent()?;
        (!parent.indexed).then_some(parent.branch)
    }

    fn is_settled(&self) -> bool {
        if !self.children.is_empty() {
            return false;
        }
        if !self.uses.is_empty() {
            return false;
        }
        true
    }
}

/// The record's branch projected from the same generation-checked anchor.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct BranchLocator(pub(super) PendLocator);

impl BranchLocator {
    pub(super) fn id(self) -> PendId {
        self.0.id()
    }

    fn depth(self) -> u8 {
        self.0.depth
    }

    pub(super) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        self.0.plan(plan);
    }

    pub(super) fn get<'a>(self, held: &'a mut TurnAccess<'_>) -> Result<&'a mut Branch, Error> {
        self.0.storage.branch(held, self.0.generation)
    }

    pub(super) fn plan_chain(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        let mut current = self;
        for _ in 1..self.depth() {
            current.plan(plan);
            current = current
                .0
                .storage
                .parent(current.0.generation)?
                .ok_or(Error::Receiver)?;
        }
        current.plan(plan);
        if let Some(origin) = current.0.storage.origin(current.0.generation)? {
            origin.plan(plan);
        }
        Ok(())
    }

    pub(super) fn check_chain(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.check_ancestry(held, false).map(|_| ())
    }

    pub(super) fn shut(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.get(held)?.admission = Admission::Shut;
        Ok(())
    }

    pub(super) fn check_ancestry(
        self,
        held: &mut TurnAccess<'_>,
        distribute: bool,
    ) -> Result<Option<super::Origin>, Error> {
        let mut origin = None;
        let mut current = Some(self);
        for _ in 0..self.depth() {
            let branch = current.ok_or(Error::Receiver)?.get(held)?;
            branch.check_open()?;
            origin = branch.origin();
            current = branch.parent();
        }
        if current.is_some() {
            return Err(Error::Receiver);
        }
        if let Some(root) = origin {
            root.check(held, distribute)?;
        }
        Ok(origin)
    }
}

pub(in crate::basis) fn derive<Permit: Copy + Send, Placement: Send + 'static>(
    source: HoldingAccess<Permit>,
    held: &mut TurnAccess<'_>,
    storage: &'static RecordStorage<Permit, Placement>,
    receiver: Installation,
    narrowed: Permit,
) -> Result<(HoldingAccess<Permit>, BranchRevoker), Error> {
    source.check_distribution(held)?;
    let parent = source.0.pend.branch();
    if usize::from(parent.depth()) == MAX_DEPTH {
        return Err(Error::Capacity);
    }
    let index = parent.get(held)?.children.prepare()?;
    let child = storage.publish_record(held, narrowed, Some(parent))?;
    let original = parent.get(held).expect("checked parent");
    original.children.insert(index, child.branch());
    original.retained_children += 1;
    Ok((
        receiver.install(held, HeldPend(child)),
        BranchRevoker {
            target: child.branch(),
            authority: parent,
        },
    ))
}

/// The target and the branch that qualifies the original revoker.
pub struct BranchRevoker {
    target: BranchLocator,
    authority: BranchLocator,
}

/// Exact locator for an admitted revocation. Recovered from the original
/// branch record, it can advance settlement without fresh revoke authority.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Sweep(pub(super) BranchLocator);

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

impl BranchRevoker {
    pub(super) fn issued(target: BranchLocator) -> Self {
        Self {
            target,
            authority: target,
        }
    }

    pub fn pend_id(&self) -> PendId {
        self.target.id()
    }

    pub fn revoke(&self) -> Result<Sweep, Error> {
        if self.target.0.storage.is_shut(self.target.0.generation)? {
            return Ok(Sweep(self.target));
        }
        let mut work = TurnWorkspace::<{ CHAIN_TURNS + 1 }>::new();
        let mut plan = work.plan();
        self.target.plan(&mut plan);
        self.authority.plan_chain(&mut plan)?;
        plan.acquire(TurnMode::Fast, |held| {
            if self.target.get(held)?.check_open().is_ok() {
                self.authority.check_chain(held)?;
                self.target.get(held)?.admission = Admission::Shut;
            }
            Ok(Sweep(self.target))
        })?
    }
}
