//! Bounded discovery. Resource owners settle their own accepted effects.

use core::{any::TypeId, num::NonZeroU64};

use crate::metal::{
    identity::treaty::{Generation, Slot as IdentitySlot},
    sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
};

use super::index::EdgeState;
use super::{Admission, Error, MAX_DEPTH, NodeAccess, PendLocator, Sweep, index};
use crate::basis::pend::reference::PendRef;

/// The resource owner's exact generational identity. Its type and original
/// scope identify which owner must interpret it and settle the use.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct UseTarget {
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

/// Exact original registration kept by the resource owner. Copied locators
/// do not retain another edge or advance discovery.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Registration {
    branch: PendLocator,
    ordinal: u64,
    target: UseTarget,
}

pub(crate) struct PreparedUse {
    branch: PendLocator,
    position: index::Position,
    target: UseTarget,
}

/// A use preflighted together with its real resource-owned retention.
/// Dropping a rejected preparation returns only that reference.
pub(crate) struct PreparedRegistration {
    prepared: PreparedUse,
    reference: PendRef,
}

/// The accepted resource record owns the original storage contribution.
/// Discovery copies only the exact registration identity.
pub(crate) struct RegisteredUse {
    reference: PendRef,
    ordinal: u64,
    target: UseTarget,
}

impl RegisteredUse {
    pub(crate) fn locator(&self) -> Registration {
        Registration {
            branch: self.reference.locator(),
            ordinal: self.ordinal,
            target: self.target,
        }
    }
}

impl PreparedRegistration {
    /// The same prepared edge participates in combined physical supply checks.
    pub(crate) fn edge(&self) -> &PreparedUse {
        &self.prepared
    }

    pub(crate) fn pend_id(&self) -> super::PendId {
        self.prepared.pend_id()
    }

    pub(crate) fn check_group<'a>(
        held: &mut TurnAccess<'_>,
        group: impl Iterator<Item = &'a Self> + Clone,
    ) -> Result<(), Error> {
        PreparedUse::check_group(held, group.map(|entry| &entry.prepared))
    }

    pub(crate) fn publish(self, held: &mut TurnAccess<'_>) -> RegisteredUse {
        let registration = self.prepared.publish(held);
        RegisteredUse {
            reference: self.reference,
            ordinal: registration.ordinal,
            target: registration.target,
        }
    }
}

impl PreparedUse {
    /// Reserve storage retention in the same preparation Turn, before any
    /// source accepts an irreversible effect.
    pub(crate) fn retain(self, held: &mut TurnAccess<'_>) -> Result<PreparedRegistration, Error> {
        let reference = PendRef::retain(self.branch, held)?;
        Ok(PreparedRegistration {
            prepared: self,
            reference,
        })
    }

    pub(crate) fn pend_id(&self) -> super::PendId {
        self.branch.id()
    }

    /// Check the actual combined slot demand before publishing any member.
    /// All candidates belong to this same held Turn. Equal pool addresses
    /// describe one supply, even when the branches and permit types differ.
    pub(crate) fn check_group<'a>(
        held: &mut TurnAccess<'_>,
        group: impl Iterator<Item = &'a Self> + Clone,
    ) -> Result<(), Error> {
        for (index, entry) in group.clone().enumerate() {
            let Some(pool) = entry.branch.storage.edge_pool() else {
                continue;
            };
            let same_pool = |other: &&Self| {
                other
                    .branch
                    .storage
                    .edge_pool()
                    .is_some_and(|other| core::ptr::eq(pool, other))
            };
            if group.clone().take(index).any(|other| same_pool(&other)) {
                continue;
            }
            pool.check_slots_held(held, group.clone().filter(same_pool).count())
                .map_err(Error::Pool)?;
        }
        Ok(())
    }

    pub(crate) fn publish(self, held: &mut TurnAccess<'_>) -> Registration {
        let material = self.branch.storage.edge_pool().map(|pool| {
            pool.occupy_value_held(held, index::EdgeMaterial::new(&self.position, self.target))
                .ok()
                .expect("checked group edge supply in the same Turn")
        });
        let mut record = self.branch.get(held).expect("preflighted branch");
        let ordinal = record.uses().insert(self.position, self.target, material);
        Registration {
            branch: self.branch,
            ordinal,
            target: self.target,
        }
    }
}

impl Registration {
    pub(crate) fn pend_id(self) -> super::PendId {
        self.branch.id()
    }

    pub(crate) fn target(self) -> UseTarget {
        self.target
    }

    pub(crate) fn plan_branch(self, plan: &mut TurnPlan<'_, '_>) {
        self.branch.plan(plan);
    }

    pub(crate) fn plan_retirement(self, plan: &mut TurnPlan<'_, '_>) {
        self.branch.plan(plan);
        self.branch.plan_edges(plan);
    }

    pub(crate) fn plan_admission(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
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

    pub(crate) fn unregister(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.branch.check_edge_supply(held, 0)?;
        let mut record = self.branch.get(held)?;
        let removed = record
            .uses()
            .remove_exact(self.ordinal, self.target)
            .ok_or(Error::Receiver)?;
        removed.release(held);
        Ok(())
    }

    /// Exact retained registration, also checked by the original Cross effect owner.
    pub(crate) fn registered(self, held: &mut TurnAccess<'_>) -> Result<bool, Error> {
        Ok(self
            .branch
            .get(held)?
            .uses()
            .contains(self.ordinal, self.target))
    }

    /// Check in a joint Turn before asking the exact resource to take over.
    pub(crate) fn check_handoff(self, held: &mut TurnAccess<'_>) -> Result<bool, Error> {
        let mut record = self.branch.get(held)?;
        if record.check_open() != Err(Error::Revoked) {
            return Err(Error::Protection);
        }
        Ok(record.uses().state(self.ordinal, self.target) == Some(EdgeState::Registered))
    }

    /// Call after the original resource has durably taken over in this Turn.
    pub(crate) fn acknowledge_handoff(self, held: &mut TurnAccess<'_>) {
        let mut record = self.branch.get(held).expect("held original branch");
        record.uses().hand_off(self.ordinal, self.target);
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
        let position = self.get(held)?.uses().prepare_after(earlier)?;
        self.check_edge_supply(held, earlier.checked_add(1).ok_or(Error::Capacity)?)?;
        Ok(PreparedUse {
            branch: self,
            position,
            target,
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

enum Candidate {
    Child(index::Edge<PendLocator>),
    Use(index::Edge<UseTarget>),
    Transferred(index::Edge<PendLocator>),
    Idle,
    Settled,
}

impl NodeAccess<'_> {
    fn select(&mut self) -> Candidate {
        let node = &mut *self.node;
        let (children, uses) = match self.resident.as_deref_mut() {
            Some(slots) => (Some(&mut slots.children), Some(&mut slots.uses)),
            None => (None, None),
        };
        let children = node.children.access(children);
        let uses = node.uses.access(uses);
        for _ in 0..3 {
            let lane = node.schedule.lane;
            node.schedule.lane = lane.next();
            match lane {
                Lane::Child => {
                    if let Some(edge) =
                        children.next(&mut node.schedule.child_after, EdgeState::Registered)
                    {
                        return Candidate::Child(edge);
                    }
                }
                Lane::Use => {
                    if let Some(edge) =
                        uses.next(&mut node.schedule.use_after, EdgeState::Registered)
                    {
                        return Candidate::Use(edge);
                    }
                }
                Lane::Transferred => {
                    if let Some(edge) =
                        children.next(&mut node.schedule.visit_after, EdgeState::HandedOff)
                    {
                        return Candidate::Transferred(edge);
                    }
                }
            }
        }
        if node.children.is_empty() && node.uses.is_empty() {
            Candidate::Settled
        } else {
            Candidate::Idle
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
    /// Visit at most MAX_DEPTH resident branches and perform one handoff or
    /// detach one shut, settled child. Physical reclamation belongs to the
    /// original storage owner. The detached child's exact generation remains
    /// in its supplied slot so that owner can reclaim it after settlement.
    pub(crate) fn discover(&self, mode: TurnMode) -> Result<Discovery, Error> {
        let root = self.0;
        let mut target = root;
        let mut via: Option<(PendLocator, index::Edge<PendLocator>)> = None;
        for _ in 0..MAX_DEPTH {
            let mut work = TurnWorkspace::<4>::new();
            let mut plan = work.plan();
            root.plan(&mut plan);
            if let Some((parent, _)) = via {
                parent.plan(&mut plan);
                parent.plan_edges(&mut plan);
            }
            target.plan(&mut plan);
            let candidate = plan.acquire(mode, |held| {
                root.get(held)?;
                if let Some((parent, edge)) = via {
                    parent.check_edge_supply(held, 0)?;
                    let mut original = match parent.get(held) {
                        Ok(original) => original,
                        Err(Error::Receiver) => return Ok(None),
                        Err(error) => return Err(error),
                    };
                    if original.children().state(edge.ordinal, target) != Some(EdgeState::HandedOff)
                    {
                        return Ok(None);
                    }
                }
                let mut record = target.get(held)?;
                if record.check_open() != Err(Error::Revoked) {
                    return Err(Error::Protection);
                }
                let candidate = record.select();
                if let (Candidate::Settled, Some((parent, edge))) = (&candidate, via) {
                    let super::Ancestry::Derived(original_parent) = &mut record.ancestry else {
                        return Err(Error::Receiver);
                    };
                    if original_parent.reference.locator() != parent
                        || original_parent.ordinal != edge.ordinal
                        || !original_parent.indexed
                    {
                        return Err(Error::Receiver);
                    }
                    original_parent.indexed = false;
                    let mut original = parent.get(held).expect("protected parent edge");
                    original
                        .children()
                        .remove_exact(edge.ordinal, target)
                        .expect("checked original child edge")
                        .release(held);
                }
                Ok(Some(candidate))
            })??;
            match candidate {
                None => return Ok(Discovery::Progress),
                Some(Candidate::Idle) => {
                    return Ok(if via.is_none() {
                        Discovery::Scanned
                    } else {
                        Discovery::Progress
                    });
                }
                Some(Candidate::Settled) => {
                    return Ok(if via.is_none() {
                        Discovery::Settled
                    } else {
                        Discovery::Progress
                    });
                }
                Some(Candidate::Use(edge)) => {
                    return Ok(Discovery::Use(Registration {
                        branch: target,
                        ordinal: edge.ordinal,
                        target: edge.value,
                    }));
                }
                Some(Candidate::Transferred(edge)) => {
                    via = Some((target, edge));
                    target = edge.value;
                }
                Some(Candidate::Child(edge)) => {
                    let mut work = TurnWorkspace::<3>::new();
                    let mut plan = work.plan();
                    root.plan(&mut plan);
                    target.plan(&mut plan);
                    edge.value.plan(&mut plan);
                    return plan.acquire(mode, |held| {
                        root.get(held)?;
                        let mut parent = match target.get(held) {
                            Ok(original) => original,
                            Err(Error::Receiver) => return Ok(Discovery::Progress),
                            Err(error) => return Err(error),
                        };
                        if parent.children().state(edge.ordinal, edge.value)
                            != Some(EdgeState::Registered)
                        {
                            return Ok(Discovery::Progress);
                        }
                        let mut child = edge.value.get(held)?;
                        if !child.retirement_parent().is_some_and(|parent| {
                            parent.branch == target
                                && parent.ordinal == edge.ordinal
                                && parent.indexed
                        }) {
                            return Err(Error::Receiver);
                        }
                        child.admission = Admission::Shut;
                        target
                            .get(held)?
                            .children()
                            .hand_off(edge.ordinal, edge.value);
                        Ok(Discovery::Progress)
                    })?;
                }
            }
        }
        // Published paths are limited to MAX_DEPTH. No longer path is valid.
        Err(Error::Protection)
    }
}
