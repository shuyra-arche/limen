//! Bounded discovery. Resource owners settle their own accepted effects.

use core::{
    any::TypeId,
    num::NonZeroU64,
    ops::ControlFlow::{self, Break, Continue},
};

use crate::utils::{
    identity::treaty::{Generation, Slot as IdentitySlot},
    sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
};

use super::index::EdgeState;
use super::{Error, MAX_DEPTH, NodeAccess, PendLocator, Sweep, index};
use crate::basis::pend::{HoldingAccess, reference::PendRef};

/// The resource owner's exact generational identity. Its type and original
/// scope identify which owner must interpret it and settle the use.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UseTarget {
    kind: TypeId,
    scope: usize,
    scope_generation: NonZeroU64,
    slot: usize,
    generation: NonZeroU64,
}

impl UseTarget {
    pub(crate) fn new<K: 'static>(
        scope: usize,
        scope_generation: impl Into<NonZeroU64>,
        slot: impl Into<usize>,
        generation: impl Into<NonZeroU64>,
    ) -> Self {
        Self {
            kind: TypeId::of::<K>(),
            scope,
            scope_generation: scope_generation.into(),
            slot: slot.into(),
            generation: generation.into(),
        }
    }

    pub(crate) fn identity<K: 'static>(
        self,
        scope: usize,
        scope_generation: Generation,
    ) -> Option<(IdentitySlot, Generation)> {
        if self.kind != TypeId::of::<K>()
            || self.scope != scope
            || self.scope_generation != scope_generation.into()
        {
            return None;
        }
        Some((
            IdentitySlot::new(self.slot)?,
            self.generation.try_into().ok()?,
        ))
    }
}

/// The exact Use index of one branch publication never reissues an
/// ordinal, even after ordinary completion or handoff. The immutable
/// target belongs to the edge. Copying this key adds no retention.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Registration {
    branch: PendLocator,
    ordinal: u64,
}

/// A preflight pins the candidate until publication or rejection. No
/// accepted edge exists yet, so it cannot protect the original storage.
pub(crate) struct PreparedUse {
    reference: PendRef,
    edge: index::Edge<UseTarget>,
}

/// The owner keeps a linear record of its exact edge. The edge itself
/// prevents reclamation through handoff and until exact unregister. A
/// stale owner cannot access a Node without planning its publication.
#[must_use]
pub(crate) struct RegisteredUse(Registration);

impl RegisteredUse {
    pub(crate) fn locator(&self) -> Registration {
        self.0
    }

    /// Under the same Turn, after all distinct targets and pools passed.
    pub(crate) fn release(self, held: &mut TurnAccess<'_>) {
        let key = self.0;
        key.branch
            .check_edge_supply(held, 0)
            .expect("planned edge pool");
        let mut node = key.branch.get(held).expect("checked branch");
        let removed = node
            .uses()
            .remove(key.ordinal)
            .expect("checked original use");
        removed.release(held);
    }
}

impl PreparedUse {
    pub(crate) fn target(&self) -> UseTarget {
        self.edge.value
    }

    pub(crate) fn pend_id(&self) -> super::PendId {
        self.reference.locator().id()
    }

    /// Check the actual combined slot demand before publishing any member.
    /// All candidates belong to this same held Turn. Equal pool addresses
    /// describe one supply, even when the branches and permit types differ.
    /// Within each branch the checked edges must form the exact next
    /// prefix. Publish that subsequence in order. Independent branches
    /// may publish in either order.
    pub(crate) fn check_group<'a>(
        held: &mut TurnAccess<'_>,
        group: impl Iterator<Item = &'a Self> + Clone,
    ) -> Result<(), Error> {
        for (index, entry) in group.clone().enumerate() {
            let branch = entry.reference.locator();
            let pool = branch.edge_pool();
            let mut earlier = 0;
            let mut first = true;
            for previous in group.clone().take(index) {
                let prior = previous.reference.locator();
                earlier += usize::from(prior == branch);
                first &= !core::ptr::eq(pool, prior.edge_pool());
            }
            if branch.get(held)?.uses().next_ordinal(earlier)? != entry.edge.ordinal {
                return Err(Error::Receiver);
            }
            if !first {
                continue;
            }
            let demand = group
                .clone()
                .filter(|other| core::ptr::eq(pool, other.reference.locator().edge_pool()))
                .count();
            pool.check_slots_held(held, demand).map_err(Error::Pool)?;
        }
        Ok(())
    }

    /// A child can be installed before this prepared Use. Its parent has
    /// a separate ordinal space, but the two edges can share a single pool.
    /// Each individual admission still checks its own index and supply.
    pub(crate) fn check_with_child<Permit: Copy>(
        &self,
        held: &mut TurnAccess<'_>,
        parent: HoldingAccess<Permit>,
    ) -> Result<(), Error> {
        let branch = self.reference.locator();
        if core::ptr::eq(branch.edge_pool(), parent.pend.edge_pool()) {
            branch.check_edge_supply(held, 2)?;
        }
        Ok(())
    }

    pub(crate) fn publish(self, held: &mut TurnAccess<'_>) -> RegisteredUse {
        let branch = self.reference.locator();
        let ordinal = self
            .edge
            .publish(held, branch, |original| &mut original.uses);
        // The index now owns the obligation. Release the preparation's
        // counted borrow before leaving this Turn.
        RegisteredUse(Registration { branch, ordinal })
    }
}

impl Registration {
    pub(crate) fn pend_id(self) -> super::PendId {
        self.branch.id()
    }

    /// Check external holdings independently of this accepted use.
    /// Descendants have their own grants.
    pub(crate) fn retains_grant(self) -> Result<bool, Error> {
        self.branch.retains_grant()
    }

    /// Only the original protected index can answer for a live use.
    pub(crate) fn target(self, held: &mut TurnAccess<'_>) -> Result<Option<UseTarget>, Error> {
        Ok(self
            .branch
            .get(held)?
            .uses()
            .lookup(self.ordinal)
            .map(|(target, _)| target))
    }

    pub(crate) fn plan_branch(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.branch.plan(plan)
    }

    pub(crate) fn plan_retirement(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.branch.plan(plan)?;
        self.branch.plan_edges(plan);
        Ok(())
    }

    pub(crate) fn plan_admission(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.branch.plan_edges(plan);
        self.branch.plan_chain(plan)
    }

    pub(crate) fn check_admission(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        if !self.registered(held)? {
            return Err(Error::Receiver);
        }
        self.branch.check_chain(held)
    }

    /// Add a use to the same branch. The parent resource and its registration
    /// are checked in the caller's joint publication Turn.
    pub(crate) fn prepare_use(
        self,
        held: &mut TurnAccess<'_>,
        target: UseTarget,
    ) -> Result<PreparedUse, Error> {
        self.check_admission(held)?;
        self.branch.prepare_use(held, target)
    }

    /// Check the original pool before a group gives up any of its owners.
    /// Retirement needs no free slots and remains possible after revocation.
    pub(crate) fn retirement_target(
        self,
        held: &mut TurnAccess<'_>,
    ) -> Result<Option<UseTarget>, Error> {
        self.branch.check_edge_supply(held, 0)?;
        self.target(held)
    }

    pub(crate) fn check_retirement(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.retirement_target(held)?.ok_or(Error::Receiver)?;
        Ok(())
    }

    /// Exact retained registration, also checked by the original Cross effect owner.
    pub(crate) fn registered(self, held: &mut TurnAccess<'_>) -> Result<bool, Error> {
        Ok(self.target(held)?.is_some())
    }

    /// A consumer lookup can race settlement. Only the original branch
    /// can tell a missing live target from an already returned use.
    pub(in crate::basis) fn handoff_pending(self, mode: TurnMode) -> Result<bool, Error> {
        let mut space = TurnWorkspace::<1>::new();
        let mut pins = [None];
        let mut plan = space.plan_with_pins(&mut pins);
        self.plan_branch(&mut plan)?;
        plan.acquire(mode, |held| self.check_handoff(held))?
    }

    /// Check in a joint Turn before asking the exact resource to take over.
    pub(crate) fn check_handoff(self, held: &mut TurnAccess<'_>) -> Result<bool, Error> {
        Ok(self.handoff_target(held)?.is_some())
    }

    pub(crate) fn handoff_target(
        self,
        held: &mut TurnAccess<'_>,
    ) -> Result<Option<UseTarget>, Error> {
        let mut record = self.branch.get(held)?;
        if record.check_open() != Err(Error::Revoked) {
            return Err(Error::Protection);
        }
        Ok(match record.uses().lookup(self.ordinal) {
            Some((target, EdgeState::Registered)) => Some(target),
            _ => None,
        })
    }

    /// Call after the original resource has durably taken over in this Turn.
    pub(crate) fn acknowledge_handoff(self, held: &mut TurnAccess<'_>) {
        let mut record = self.branch.get(held).expect("held original branch");
        record.uses().hand_off(self.ordinal);
    }
}

impl PendLocator {
    pub(in crate::basis::pend) fn prepare_use(
        self,
        held: &mut TurnAccess<'_>,
        target: UseTarget,
    ) -> Result<PreparedUse, Error> {
        self.prepare_use_after(held, target, 0)
    }

    pub(in crate::basis::pend) fn prepare_use_after(
        self,
        held: &mut TurnAccess<'_>,
        target: UseTarget,
        earlier: usize,
    ) -> Result<PreparedUse, Error> {
        let ordinal = self.get(held)?.uses().next_ordinal(earlier)?;
        self.check_edge_supply(held, earlier.checked_add(1).ok_or(Error::Capacity)?)?;
        Ok(PreparedUse {
            reference: PendRef::retain(self, held)?,
            edge: index::Edge {
                ordinal,
                value: target,
            },
        })
    }
}

pub(crate) enum Discovery {
    Progress,
    Use(Registration),
    Scanned,
    Settled,
}

#[derive(Clone, Copy)]
enum Lane {
    Child,
    Use,
    Transferred,
}

impl Lane {
    const fn next(self) -> Self {
        match self {
            Self::Child => Self::Use,
            Self::Use => Self::Transferred,
            Self::Transferred => Self::Child,
        }
    }
}

/// Round-robin hints for each lane. Only the exact edge records handoff.
pub(super) struct Schedule {
    lane: Lane,
    child_after: u64,
    use_after: u64,
    visit_after: u64,
}

impl Schedule {
    pub(super) const NEW: Self = Self {
        lane: Lane::Child,
        child_after: 0,
        use_after: 0,
        visit_after: 0,
    };
}

impl NodeAccess<'_> {
    /// Advance the current lane under its original Turn. Only a child edge
    /// continues discovery into another Turn, with its exact selected state.
    fn select(
        &mut self,
        branch: PendLocator,
    ) -> ControlFlow<Discovery, (EdgeState, index::Edge<PendLocator>)> {
        let node = &mut self.state.branch;
        let children = &node.children;
        let uses = &node.uses;
        for _ in 0..3 {
            let lane = node.schedule.lane;
            node.schedule.lane = lane.next();
            match lane {
                Lane::Child => {
                    if let Some(edge) =
                        children.next(&mut node.schedule.child_after, EdgeState::Registered)
                    {
                        return Continue((EdgeState::Registered, edge));
                    }
                }
                Lane::Use => {
                    if let Some(edge) =
                        uses.next(&mut node.schedule.use_after, EdgeState::Registered)
                    {
                        return Break(Discovery::Use(Registration {
                            branch,
                            ordinal: edge.ordinal,
                        }));
                    }
                }
                Lane::Transferred => {
                    if let Some(edge) =
                        children.next(&mut node.schedule.visit_after, EdgeState::HandedOff)
                    {
                        return Continue((EdgeState::HandedOff, edge));
                    }
                }
            }
        }
        if node.edges_settled() {
            Break(Discovery::Settled)
        } else {
            Break(Discovery::Scanned)
        }
    }
}

/// Progress of the branch's own revocation sweep.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SweepProgress {
    Pending,
    AwaitUse,
    Settled,
}

impl Sweep {
    /// Advance a bounded branch step. Accepted resource uses remain the
    /// responsibility of their registered owners.
    pub fn advance(&self, mode: TurnMode) -> Result<SweepProgress, Error> {
        Ok(match self.discover(mode)? {
            Discovery::Progress | Discovery::Scanned => SweepProgress::Pending,
            Discovery::Use(_) => SweepProgress::AwaitUse,
            Discovery::Settled => SweepProgress::Settled,
        })
    }
}

impl Sweep {
    /// Visit at most MAX_DEPTH branches and perform one handoff or
    /// detach one shut, settled child. Physical reclamation belongs to the
    /// original storage owner. The detached child's exact generation remains
    /// in its supplied slot so that owner can reclaim it after settlement.
    pub(crate) fn discover(&self, mode: TurnMode) -> Result<Discovery, Error> {
        let root = self.0;
        let mut via: Option<(PendLocator, index::Edge<PendLocator>)> = None;
        for _ in 0..MAX_DEPTH {
            let target = via.map_or(root, |(_, edge)| edge.value);
            let mut work = TurnWorkspace::<4>::new();
            let mut pins = [const { None }; 3];
            let mut plan = work.plan_with_pins(&mut pins);
            root.plan(&mut plan)?;
            if let Some((parent, _)) = via {
                parent.plan(&mut plan)?;
                parent.plan_edges(&mut plan);
            }
            target.plan(&mut plan)?;
            let step = plan.acquire(mode, |held| {
                root.get(held)?;
                if let Some((parent, edge)) = via {
                    parent.check_edge_supply(held, 0)?;
                    let mut original = match parent.get(held) {
                        Ok(original) => original,
                        Err(Error::Receiver) => return Ok(Break(Discovery::Progress)),
                        Err(error) => return Err(error),
                    };
                    if original.children().lookup(edge.ordinal)
                        != Some((target, EdgeState::HandedOff))
                    {
                        return Ok(Break(Discovery::Progress));
                    }
                }
                let mut record = target.get(held)?;
                if record.check_open() != Err(Error::Revoked) {
                    return Err(Error::Protection);
                }
                match (via, record.select(target)) {
                    (Some((parent, edge)), Break(Discovery::Settled)) => {
                        record.detach_parent(parent, edge.ordinal)?;
                        let mut original = parent.get(held).expect("protected parent edge");
                        let removed = original
                            .children()
                            .remove(edge.ordinal)
                            .expect("checked original child edge");
                        original.state.branch.detached_children += 1;
                        removed.release(held);
                        Ok(Break(Discovery::Progress))
                    }
                    (Some(_), Break(Discovery::Scanned)) => Ok(Break(Discovery::Progress)),
                    (_, step) => Ok(step),
                }
            })??;
            match step {
                Break(result) => return Ok(result),
                Continue((EdgeState::HandedOff, edge)) => via = Some((target, edge)),
                Continue((EdgeState::Registered, edge)) => {
                    let mut work = TurnWorkspace::<3>::new();
                    let mut pins = [const { None }; 3];
                    let mut plan = work.plan_with_pins(&mut pins);
                    root.plan(&mut plan)?;
                    target.plan(&mut plan)?;
                    edge.value.plan(&mut plan)?;
                    return plan.acquire(mode, |held| {
                        root.get(held)?;
                        let mut parent = match target.get(held) {
                            Ok(original) => original,
                            Err(Error::Receiver) => return Ok(Discovery::Progress),
                            Err(error) => return Err(error),
                        };
                        if parent.children().lookup(edge.ordinal)
                            != Some((edge.value, EdgeState::Registered))
                        {
                            return Ok(Discovery::Progress);
                        }
                        let child = edge.value.get(held)?;
                        child.check_indexed_parent(target, edge.ordinal)?;
                        child.state.branch.close();
                        target.get(held)?.children().hand_off(edge.ordinal);
                        Ok(Discovery::Progress)
                    })?;
                }
            }
        }
        // Published paths are limited to MAX_DEPTH. No longer path is valid.
        Err(Error::Protection)
    }
}
