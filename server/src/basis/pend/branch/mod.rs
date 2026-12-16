//! Node admission, immutable ancestry, and indexed revocation work.

use crate::basis::qualification::{Receive, Seal};
use core::num::NonZeroUsize;

mod index;
pub use index::EdgeMaterial;
use index::Index;
mod revocation;
pub(crate) use revocation::Discovery;
pub(crate) use revocation::UseTarget;
pub(crate) use revocation::{PreparedUse, RegisteredUse, Registration};
mod observation;
pub use observation::ShutPermit;
pub(in crate::basis) use observation::{DeriveSeal, IssueSeal};
pub(crate) use observation::{
    PreparedShutObservation, ShutBranch, ShutObservation, ShutObservationLocator,
};
pub use revocation::SweepProgress;
#[cfg(test)]
#[path = "../../../../tests/basis/pend/branch.rs"]
mod tests;

use crate::utils::sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace};

#[cfg(test)]
use super::holding::DeliveryMode;
use super::{
    Error,
    location::{PendId, PendLocator, PendPool},
};
use super::{
    holding::{HeldPend, HoldingAccess, HoldingSlot, PreparedPosition},
    reference::{PendRef, RecordObservation},
};

/// Maximum number of branch records in an admission chain.
pub(crate) const MAX_DEPTH: usize = 4;
/// Authority requires each Pend and the publishing Root, not the edge supply.
pub(crate) const AUTHORITY_TURNS: usize = MAX_DEPTH + 1;
/// Derivation or use registration additionally joins the inherited edge pool.
pub(crate) const CHAIN_TURNS: usize = AUTHORITY_TURNS + 1;

const CHILDREN: usize = 4;
const USES: usize = 4;

/// A child owns this reference until its original parent relation settles,
/// even after revocation has detached the parent's discovery edge.
pub(super) struct Parent {
    reference: PendRef,
    ordinal: u64,
}

impl Parent {
    fn locator(&self, indexed: bool) -> ParentLocator {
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
    ordinal: u64,
    indexed: bool,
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
        if parent.state.retained_children == 0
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
        parent.state.retained_children -= 1;
        if let Some(removed) = removed {
            removed.release(held);
        }
    }
}

pub(super) enum Ancestry {
    Private,
    Origin(super::RootRef),
    Derived(Parent),
}

#[derive(Clone, Copy)]
pub(super) enum AncestryLocator {
    Private,
    Origin(super::RootRef),
    Derived(PendLocator),
}

impl Ancestry {
    pub(super) fn topology(&self) -> AncestryLocator {
        match self {
            Self::Private => AncestryLocator::Private,
            Self::Origin(origin) => AncestryLocator::Origin(*origin),
            Self::Derived(parent) => AncestryLocator::Derived(parent.reference.locator()),
        }
    }

    pub(super) fn origin(&self) -> Option<super::RootRef> {
        match self {
            Self::Origin(origin) => Some(*origin),
            _ => None,
        }
    }

    pub(super) fn parent(&self) -> Option<PendLocator> {
        match self {
            Self::Derived(parent) => Some(parent.reference.locator()),
            _ => None,
        }
    }
}

/// Ending the last installed holding does not close this node's gate.
#[derive(Clone, Copy)]
enum Holdings {
    Held(NonZeroUsize),
    Exhausted,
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

/// The stable record owns its actual common state protection.
pub(super) struct Node {
    pub(super) locator: PendLocator,
    pub(super) ancestry: Ancestry,
    pub(super) state: TurnLock<State>,
}

pub(super) struct State {
    holdings: Holdings,
    gate: Gate,
    parent_indexed: bool,
    // A parent cannot acquire new children after detaching a shut edge.
    // Live plus detached children therefore never exceed CHILDREN.
    retained_children: u8,
    children: Index<PendLocator, CHILDREN>,
    uses: Index<UseTarget, USES>,
    schedule: revocation::Schedule,
}

impl Node {
    pub(super) fn new(locator: PendLocator, ancestry: Ancestry) -> Self {
        let parent_indexed = matches!(&ancestry, Ancestry::Derived(_));
        Self {
            locator,
            ancestry,
            state: TurnLock::new(State {
                holdings: Holdings::Held(NonZeroUsize::MIN),
                gate: Gate::Opened,
                parent_indexed,
                retained_children: 0,
                children: Index::new(),
                uses: Index::new(),
                schedule: revocation::Schedule::NEW,
            }),
        }
    }

    /// Observe the actual retained Node without rediscovering its supplier.
    pub(super) fn observe(&self) -> Result<RecordObservation, Error> {
        Ok(self.state.acquire(|state| RecordObservation {
            holdings: state.holding_count(),
            revoked: state.gate.check_open() == Err(Error::Revoked),
        })?)
    }
}

impl State {
    pub(super) fn holding_count(&self) -> usize {
        match self.holdings {
            Holdings::Held(count) => count.get(),
            Holdings::Exhausted => 0,
        }
    }
}

/// The exact stable Node Turn protects its logical indices.
pub(super) struct NodeAccess<'a> {
    ancestry: &'a Ancestry,
    state: &'a mut State,
}

impl<'a> NodeAccess<'a> {
    pub(super) fn new(ancestry: &'a Ancestry, state: &'a mut State) -> Self {
        Self { ancestry, state }
    }

    pub(super) fn check_open(&self) -> Result<(), Error> {
        self.state.gate.check_open()
    }

    pub(super) fn holding_count(&self) -> usize {
        self.state.holding_count()
    }

    pub(super) fn share(&mut self) -> Result<(), Error> {
        let Holdings::Held(count) = self.state.holdings else {
            return Err(Error::Exhausted);
        };
        self.state.holdings = Holdings::Held(count.checked_add(1).ok_or(Error::Capacity)?);
        Ok(())
    }

    pub(super) fn consume(&mut self) -> Result<(), Error> {
        let Holdings::Held(count) = self.state.holdings else {
            return Err(Error::Exhausted);
        };
        self.state.holdings = match NonZeroUsize::new(count.get() - 1) {
            Some(remaining) => Holdings::Held(remaining),
            None => Holdings::Exhausted,
        };
        Ok(())
    }

    pub(super) fn topology(&self) -> AncestryLocator {
        self.ancestry.topology()
    }

    pub(super) fn parent(&self) -> Option<PendLocator> {
        self.ancestry.parent()
    }

    pub(super) fn origin(&self) -> Option<super::RootRef> {
        self.ancestry.origin()
    }

    pub(super) fn can_reclaim(&self) -> bool {
        self.state.retained_children == 0
            && self.state.children.is_empty()
            && self.state.uses.is_empty()
    }

    pub(super) fn retirement_parent(&self) -> Option<ParentLocator> {
        match self.ancestry {
            Ancestry::Derived(parent) => Some(parent.locator(self.state.parent_indexed)),
            _ => None,
        }
    }

    fn detach_parent(&mut self, parent: PendLocator, ordinal: u64) -> Result<(), Error> {
        let original = self.retirement_parent().ok_or(Error::Receiver)?;
        if original.branch != parent || original.ordinal != ordinal || !original.indexed {
            return Err(Error::Receiver);
        }
        self.state.parent_indexed = false;
        Ok(())
    }

    pub(super) fn detached_parent(&self) -> Option<PendLocator> {
        let parent = self.retirement_parent()?;
        (!parent.indexed).then_some(parent.branch)
    }

    fn children(&mut self) -> index::Access<'_, PendLocator, CHILDREN> {
        self.state.children.access()
    }

    fn uses(&mut self) -> index::Access<'_, UseTarget, USES> {
        self.state.uses.access()
    }
}

impl<P: Copy + Send> HoldingAccess<P> {
    pub(super) fn original_root(
        self,
        held: &mut TurnAccess<'_>,
        origin: super::RootRef,
    ) -> PendLocator {
        let root = self.0.pend;
        let reference = self
            .0
            .slot
            .reference(held, self.0.generation)
            .expect("just installed holding");
        assert!(reference.locator() == root);
        let original = reference.0.get().ancestry.origin();
        assert!(original == Some(origin));
        root
    }
}

impl PendLocator {
    pub(in crate::basis) fn close_from_origin(
        self,
        held: &mut TurnAccess<'_>,
        origin: super::RootRef,
    ) -> Result<Sweep, Error> {
        let branch = self.get(held)?;
        if branch.origin() != Some(origin) {
            return Err(Error::Receiver);
        }
        branch.state.gate = Gate::Closed;
        Ok(Sweep(self))
    }

    pub(super) fn plan_chain(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        let mut current = self;
        for _ in 0..MAX_DEPTH {
            match current.plan_ancestry(plan)? {
                AncestryLocator::Derived(parent) => current = parent,
                AncestryLocator::Origin(origin) => {
                    origin.plan(plan);
                    return Ok(());
                }
                AncestryLocator::Private => return Ok(()),
            }
        }
        Err(Error::Receiver)
    }

    pub(super) fn check_chain(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.check_ancestry(held, false).map(|_| ())
    }

    pub(super) fn check_ancestry(
        self,
        held: &mut TurnAccess<'_>,
        distribute: bool,
    ) -> Result<(Option<super::RootRef>, usize), Error> {
        let mut current = self;
        for depth in 1..=MAX_DEPTH {
            let branch = current.get(held)?;
            branch.check_open()?;
            if let Some(parent) = branch.parent() {
                current = parent;
                continue;
            }
            let origin = branch.origin();
            if let Some(root) = origin {
                root.check(held, distribute)?;
            }
            return Ok((origin, depth));
        }
        Err(Error::Receiver)
    }
}

/// Preparation owns no published authority. The producer fixes its own
/// completion before passing this admission to another owner.
#[must_use]
pub(in crate::basis) struct Derivation<'a, 'turn, Permit: 'static, F> {
    held: &'a mut TurnAccess<'turn>,
    source: HoldingAccess<Permit>,
    narrowed: Permit,
    finish: F,
}

impl<'a, 'turn, Permit, F> Derivation<'a, 'turn, Permit, F>
where
    Permit: Copy + Send + Sync + 'static,
    F: FnOnce(&mut TurnAccess<'turn>, HoldingAccess<Permit>),
{
    pub(in crate::basis) fn new(
        held: &'a mut TurnAccess<'turn>,
        source: HoldingAccess<Permit>,
        narrowed: Permit,
        _seal: impl Seal<Permit>,
        finish: F,
    ) -> Self {
        Self {
            held,
            source,
            narrowed,
            finish,
        }
    }

    /// The ordinary typed receiver has no separate receive receipt.
    pub(in crate::basis) fn commit(
        self,
        pool: &'static PendPool<Permit>,
        receiver: &'static HoldingSlot<Permit>,
    ) -> Result<(HoldingAccess<Permit>, BranchRevoker), Error> {
        let receiver = receiver.prepare(self.held)?;
        self.commit_at(pool, receiver, |_, holding| holding)
    }

    /// Only the receiving owner can appoint a different receive contract.
    /// Its exact position is checked before the child is published and its
    /// receipt is settled before the result can escape.
    pub(in crate::basis) fn commit_receive<R, E: From<Error>>(
        self,
        pool: &'static PendPool<Permit>,
        prepare: impl FnOnce(&mut TurnAccess<'turn>) -> Result<PreparedPosition, E>,
        receive: impl FnOnce(&mut TurnAccess<'turn>, HoldingAccess<Permit>) -> R,
        _seal: impl Receive,
    ) -> Result<(R, BranchRevoker), E> {
        let receiver = prepare(self.held)?;
        Ok(self.commit_at(pool, receiver, receive)?)
    }

    fn commit_at<R>(
        self,
        pool: &'static PendPool<Permit>,
        receiver: PreparedPosition,
        receive: impl FnOnce(&mut TurnAccess<'turn>, HoldingAccess<Permit>) -> R,
    ) -> Result<(R, BranchRevoker), Error> {
        let held = self.held;
        let (holding, revoker) = derive(self.source, held, receiver, self.narrowed, pool)?;
        (self.finish)(held, holding);
        Ok((receive(held, holding), revoker))
    }

    // Private synthetic fixtures exercise the actual Pend transition.
    #[cfg(test)]
    pub(in crate::basis) fn fixture(
        held: &'a mut TurnAccess<'turn>,
        source: HoldingAccess<Permit>,
        narrowed: Permit,
        finish: F,
    ) -> Self {
        Self {
            held,
            source,
            narrowed,
            finish,
        }
    }
}

/// The last fallible step is publishing the typed child record. Its edge
/// supply is already reserved by the protected capacity check.
pub(super) fn derive<Permit: Copy + Send + Sync>(
    source: HoldingAccess<Permit>,
    held: &mut TurnAccess<'_>,
    receiver: PreparedPosition,
    narrowed: Permit,
    supply: &'static PendPool<Permit>,
) -> Result<(HoldingAccess<Permit>, BranchRevoker), Error> {
    let (_, depth) = source.resolve_distribution_with_depth(held)?;
    receiver.check::<Permit>(held)?;
    let parent = source.0.pend;
    if depth == MAX_DEPTH {
        return Err(Error::Capacity);
    }
    let pool = parent.edge_pool();
    // A supplied tree inherits the actual edge source at derivation.
    if !core::ptr::eq(pool, supply.scope.edge_pool()) {
        return Err(Error::Protection);
    }
    let index = parent.get(held)?.children().prepare()?;
    parent.check_edge_supply(held, 1)?;
    let parent_edge = Parent {
        reference: PendRef::retain(parent, held)?,
        ordinal: index.ordinal,
    };
    let (_, reference) = supply.publish_record(held, &narrowed, Ancestry::Derived(parent_edge))?;
    let child = reference.locator();
    // The child record is published only after checking the actual edge
    // supply. Its typed record pool cannot consume an EdgeMaterial slot.
    let material = pool
        .occupy_value_held(held, EdgeMaterial::new(&index, child))
        .ok()
        .expect("checked child supply in the same Turn");
    let mut original = parent.get(held).expect("checked parent");
    original.children().insert(index, child, material);
    original.state.retained_children += 1;
    Ok((
        receiver.install(held, HeldPend(reference)),
        BranchRevoker {
            target: child,
            authority: parent,
        },
    ))
}

/// The target and the branch that qualifies the original revoker.
pub struct BranchRevoker {
    target: PendLocator,
    authority: PendLocator,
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

impl BranchRevoker {
    pub(super) fn issued(target: PendLocator) -> Self {
        Self {
            target,
            authority: target,
        }
    }

    pub fn pend_id(&self) -> PendId {
        self.target.id()
    }

    pub fn revoke(&self) -> Result<Sweep, Error> {
        if self.target.is_shut()? {
            return Ok(Sweep(self.target));
        }
        let mut work = TurnWorkspace::<{ AUTHORITY_TURNS + 1 }>::new();
        let mut pins = [const { None }; MAX_DEPTH + 1];
        let mut plan = work.plan_with_pins(&mut pins);
        self.target.plan(&mut plan)?;
        self.authority.plan_chain(&mut plan)?;
        plan.acquire(TurnMode::Fast, |held| {
            if self.target.get(held)?.check_open().is_ok() {
                self.authority.check_chain(held)?;
                self.target.get(held)?.state.gate = Gate::Closed;
            }
            Ok(Sweep(self.target))
        })?
    }
}
