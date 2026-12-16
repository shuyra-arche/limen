//! The immutable source of a published record and its protected ledger.
//! Only the original producer can admit, attach or settle its dependency.

use super::{
    Error, HoldingAccess, HoldingSlot, PendId, PendLocator, PendPool, PreparedPosition, Sweep,
    branch::{Branch, Child, MAX_DEPTH, Parent, ParentLocator},
    reference::RecordObservation,
};
use crate::basis::qualification::{Receive, Seal};
use crate::utils::sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace};
use core::num::NonZeroUsize;

/// Authority requires each Pend and the publishing Root, not the edge supply.
pub(crate) const AUTHORITY_TURNS: usize = MAX_DEPTH + 1;
/// Derivation or use registration additionally joins the inherited edge pool.
pub(crate) const CHAIN_TURNS: usize = AUTHORITY_TURNS + 1;

/// One source shape for retained material, discovery and final settlement.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Source<P = Parent> {
    Private,
    Origin(super::RootRef),
    Derived(P),
}

impl Source<PendLocator> {
    pub(super) fn plan_retirement(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        match self {
            Self::Private => (),
            Self::Origin(origin) => origin.plan(plan),
            Self::Derived(parent) => {
                parent.plan(plan)?;
                parent.plan_edges(plan);
            }
        }
        Ok(())
    }
}

impl Source<ParentLocator> {
    pub(super) fn check_reclaim(
        self,
        held: &mut TurnAccess<'_>,
        target: PendLocator,
    ) -> Result<(), Error> {
        match self {
            Self::Private => Ok(()),
            Self::Origin(origin) => origin.check_reclaim(held),
            Self::Derived(parent) => parent.check_reclaim(held, target),
        }
    }
    pub(super) fn finish_reclaim(self, held: &mut TurnAccess<'_>, target: PendLocator) {
        match self {
            Self::Private => (),
            Self::Origin(origin) => origin.release_root(held, target),
            Self::Derived(parent) => parent.finish_reclaim(held, target),
        }
    }
}

impl Source {
    pub(super) fn topology(&self) -> Source<PendLocator> {
        match self {
            Self::Private => Source::Private,
            Self::Origin(origin) => Source::Origin(*origin),
            Self::Derived(parent) => Source::Derived(parent.reference.locator()),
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

/// The stable record owns its actual common state protection.
pub(super) struct Node {
    pub(super) locator: PendLocator,
    pub(super) ancestry: Source,
    pub(super) state: TurnLock<State>,
}

pub(super) struct State {
    holdings: Holdings,
    pub(super) branch: Branch,
}

impl Node {
    pub(super) fn new(locator: PendLocator, ancestry: Source) -> Self {
        let parent_indexed = matches!(&ancestry, Source::Derived(_));
        Self {
            locator,
            ancestry,
            state: TurnLock::new(State {
                holdings: Holdings::Held(NonZeroUsize::MIN),
                branch: Branch::new(parent_indexed),
            }),
        }
    }

    /// Observe the actual retained Node without rediscovering its supplier.
    pub(super) fn observe(&self) -> Result<RecordObservation, Error> {
        Ok(self.state.acquire(|state| RecordObservation {
            holdings: state.holding_count(),
            revoked: state.branch.check_open() == Err(Error::Revoked),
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
    ancestry: &'a Source,
    pub(super) state: &'a mut State,
}

impl<'a> NodeAccess<'a> {
    pub(super) fn new(ancestry: &'a Source, state: &'a mut State) -> Self {
        Self { ancestry, state }
    }

    pub(super) fn check_open(&self) -> Result<(), Error> {
        self.state.branch.check_open()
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

    pub(super) fn topology(&self) -> Source<PendLocator> {
        self.ancestry.topology()
    }

    pub(super) fn parent(&self) -> Option<PendLocator> {
        self.ancestry.parent()
    }

    pub(super) fn origin(&self) -> Option<super::RootRef> {
        self.ancestry.origin()
    }

    pub(super) fn can_reclaim(&self) -> bool {
        self.state.branch.can_reclaim()
    }

    pub(super) fn settlement(&self) -> Source<ParentLocator> {
        match self.ancestry {
            Source::Private => Source::Private,
            Source::Origin(origin) => Source::Origin(*origin),
            Source::Derived(parent) => {
                Source::Derived(parent.locator(self.state.branch.parent_indexed))
            }
        }
    }

    pub(super) fn retirement_parent(&self) -> Option<ParentLocator> {
        match self.ancestry {
            Source::Derived(parent) => Some(parent.locator(self.state.branch.parent_indexed)),
            _ => None,
        }
    }

    pub(super) fn detach_parent(&mut self, parent: PendLocator, ordinal: u64) -> Result<(), Error> {
        let original = self.retirement_parent().ok_or(Error::Receiver)?;
        if original.branch != parent || original.ordinal != ordinal || !original.indexed {
            return Err(Error::Receiver);
        }
        self.state.branch.parent_indexed = false;
        Ok(())
    }

    pub(super) fn detached_parent(&self) -> Option<PendLocator> {
        let parent = self.retirement_parent()?;
        (!parent.indexed).then_some(parent.branch)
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
        branch.state.branch.close();
        Ok(Sweep(self))
    }

    pub(super) fn plan_chain(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        let mut current = self;
        for _ in 0..MAX_DEPTH {
            match current.plan_ancestry(plan)? {
                Source::Derived(parent) => current = parent,
                Source::Origin(origin) => {
                    origin.plan(plan);
                    return Ok(());
                }
                Source::Private => return Ok(()),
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
    let parent = source.pend;
    if depth == MAX_DEPTH {
        return Err(Error::Capacity);
    }
    let pool = parent.edge_pool();
    // A supplied tree inherits the actual edge source at derivation.
    if !core::ptr::eq(pool, supply.scope.edge_pool()) {
        return Err(Error::Protection);
    }

    let (edge, link) = Child::prepare(parent, held)?;
    supply.publish_dependency(
        held,
        receiver,
        narrowed,
        Source::Derived(edge),
        |held, child| {
            link.attach(held, child);
            BranchRevoker {
                target: child,
                authority: parent,
            }
        },
    )
}

impl<P: Copy + Send + Sync> PendPool<P> {
    /// Last fallible step is the record publication. The producer's
    /// preflighted reverse edge and the destination are committed in this Turn.
    pub(super) fn publish_dependency(
        &'static self,
        held: &mut TurnAccess<'_>,
        receiver: PreparedPosition,
        permit: P,
        source: Source,
        attach: impl FnOnce(&mut TurnAccess<'_>, PendLocator) -> BranchRevoker,
    ) -> Result<(HoldingAccess<P>, BranchRevoker), Error> {
        let (_, reference) = self.publish_record(held, &permit, source)?;
        let revoker = attach(held, reference.locator());
        Ok((receiver.install(held, reference.into_holding()), revoker))
    }
}

/// The target and the branch that qualifies the original revoker.
pub struct BranchRevoker {
    pub(super) target: PendLocator,
    pub(super) authority: PendLocator,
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
                self.target.get(held)?.state.branch.close();
            }
            Ok(Sweep(self.target))
        })?
    }
}
