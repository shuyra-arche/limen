//! Bounded discovery. Resource owners settle their own accepted effects.

use core::any::TypeId;

use crate::metal::{
    identity::treaty::{Generation, Slot as IdentitySlot},
    sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
};

use super::{Admission, Branch, BranchLocator, Error, MAX_DEPTH, Sweep, index};

/// The resource owner's exact generational identity. Its type and original
/// scope identify which owner must interpret it and settle the use.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct UseTarget(TargetIdentity);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TargetIdentity {
    Scoped {
        kind: TypeId,
        scope: usize,
        scope_generation: Generation,
        slot: IdentitySlot,
        generation: Generation,
    },
    #[cfg(limen_target)]
    SourceObservation {
        slot_address: usize,
        source_generation: core::num::NonZeroU64,
        observation_generation: core::num::NonZeroU64,
    },
}

impl UseTarget {
    pub(crate) fn new<K: 'static>(
        scope: usize,
        scope_generation: Generation,
        slot: IdentitySlot,
        generation: Generation,
    ) -> Self {
        Self(TargetIdentity::Scoped {
            kind: TypeId::of::<K>(),
            scope,
            scope_generation,
            slot,
            generation,
        })
    }

    #[cfg(limen_target)]
    pub(crate) fn source_observation(
        slot_address: usize,
        source_generation: core::num::NonZeroU64,
        observation_generation: core::num::NonZeroU64,
    ) -> Self {
        Self(TargetIdentity::SourceObservation {
            slot_address,
            source_generation,
            observation_generation,
        })
    }

    pub(crate) fn identity<K: 'static>(
        self,
        scope: usize,
        scope_generation: Generation,
    ) -> Option<(IdentitySlot, Generation)> {
        match self.0 {
            TargetIdentity::Scoped {
                kind,
                scope: original,
                scope_generation: epoch,
                slot,
                generation,
            } if kind == TypeId::of::<K>() && original == scope && epoch == scope_generation => {
                Some((slot, generation))
            }
            _ => None,
        }
    }
}

/// Exact original registration kept by the resource owner. Copied locators
/// do not retain another edge or advance discovery.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Registration {
    branch: BranchLocator,
    ordinal: u64,
    target: UseTarget,
}

pub(crate) struct PreparedUse {
    branch: BranchLocator,
    position: index::Position,
    target: UseTarget,
}

impl PreparedUse {
    #[cfg(limen_target)]
    pub(crate) fn branch_id(&self) -> super::BranchId {
        self.branch.id()
    }

    pub(crate) fn publish(self, held: &mut TurnAccess<'_>) -> Registration {
        let record = self.branch.get(held).expect("preflighted branch");
        let ordinal = record.uses.insert(self.position, self.target);
        Registration {
            branch: self.branch,
            ordinal,
            target: self.target,
        }
    }
}

impl Registration {
    #[cfg(limen_target)]
    pub(crate) fn branch_id(self) -> super::BranchId {
        self.branch.id()
    }

    pub(crate) fn target(self) -> UseTarget {
        self.target
    }

    pub(crate) fn plan_branch(self, plan: &mut TurnPlan<'_, '_>) {
        self.branch.plan(plan);
    }

    #[cfg(limen_target)]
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
        let record = self.branch.get(held)?;
        if !record.uses.remove_exact(self.ordinal, self.target) {
            return Err(Error::Receiver);
        }
        Ok(())
    }

    pub(super) fn registered(self, held: &mut TurnAccess<'_>) -> Result<bool, Error> {
        Ok(self
            .branch
            .get(held)?
            .uses
            .contains(self.ordinal, self.target))
    }

    /// Check in a joint Turn before asking the exact resource to take over.
    pub(crate) fn check_handoff(self, held: &mut TurnAccess<'_>) -> Result<bool, Error> {
        let record = self.branch.get(held)?;
        if record.check_open() != Err(Error::Revoked) {
            return Err(Error::Protection);
        }
        Ok(record
            .uses
            .after(record.use_after)
            .is_some_and(|edge| edge.ordinal == self.ordinal && edge.value == self.target))
    }

    /// Call after the original resource has durably taken over in this Turn.
    pub(crate) fn acknowledge_handoff(self, held: &mut TurnAccess<'_>) {
        let record = self.branch.get(held).expect("held original branch");
        let original = record
            .uses
            .after(record.use_after)
            .expect("original use edge");
        assert_eq!(original.ordinal, self.ordinal);
        assert_eq!(original.value, self.target);
        record.use_after = self.ordinal;
    }
}

impl BranchLocator {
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
        let position = self.get(held)?.uses.prepare_after(earlier)?;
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

/// Scheduling positions are separate from both evidence cursors. Selecting
/// a Busy candidate gives the other lanes a turn without acknowledging it.
pub(super) struct Schedule {
    lane: Lane,
    visit_after: u64,
}

impl Schedule {
    pub(super) const NEW: Self = Self {
        lane: Lane::Child,
        visit_after: 0,
    };
}

enum Candidate {
    Child(index::Edge<BranchLocator>),
    Use(index::Edge<UseTarget>),
    Transferred(index::Edge<BranchLocator>),
    Idle,
    Settled,
}

impl Branch {
    fn select(&mut self) -> Candidate {
        for _ in 0..3 {
            let lane = self.schedule.lane;
            self.schedule.lane = lane.next();
            match lane {
                Lane::Child => {
                    if let Some(edge) = self.children.after(self.child_after) {
                        return Candidate::Child(edge);
                    }
                }
                Lane::Use => {
                    if let Some(edge) = self.uses.after(self.use_after) {
                        return Candidate::Use(edge);
                    }
                }
                Lane::Transferred => {
                    let after = self.schedule.visit_after;
                    if let Some(edge) = self
                        .children
                        .after_through(after, self.child_after)
                        .or_else(|| self.children.after_through(0, after.min(self.child_after)))
                    {
                        self.schedule.visit_after = edge.ordinal;
                        return Candidate::Transferred(edge);
                    }
                }
            }
        }
        if self.children.is_empty() && self.uses.is_empty() {
            Candidate::Settled
        } else {
            Candidate::Idle
        }
    }
}

/// Progress of the branch's own revocation sweep.
#[cfg(limen_target)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SweepProgress {
    Pending,
    AwaitUse,
    Settled,
}

#[cfg(limen_target)]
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
        let mut via: Option<(BranchLocator, index::Edge<BranchLocator>)> = None;
        for _ in 0..MAX_DEPTH {
            let mut work = TurnWorkspace::<3>::new();
            let mut plan = work.plan();
            root.plan(&mut plan);
            if let Some((parent, _)) = via {
                parent.plan(&mut plan);
            }
            target.plan(&mut plan);
            let candidate = plan.acquire(mode, |held| {
                root.get(held)?;
                if let Some((parent, edge)) = via {
                    let original = match parent.get(held) {
                        Ok(original) => original,
                        Err(Error::Receiver) => return Ok(None),
                        Err(error) => return Err(error),
                    };
                    if original.child_after < edge.ordinal
                        || !original.children.contains(edge.ordinal, target)
                    {
                        return Ok(None);
                    }
                }
                let record = target.get(held)?;
                if record.check_open() != Err(Error::Revoked) {
                    return Err(Error::Protection);
                }
                let candidate = record.select();
                if let (Candidate::Settled, Some((parent, edge))) = (&candidate, via) {
                    let original_parent = record
                        .parent
                        .as_mut()
                        .filter(|original| original.branch == parent && original.indexed)
                        .ok_or(Error::Receiver)?;
                    original_parent.indexed = false;
                    let original = parent.get(held).expect("protected parent edge");
                    assert!(original.children.contains(edge.ordinal, target));
                    assert!(original.children.remove(target));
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
                        let parent = match target.get(held) {
                            Ok(original) => original,
                            Err(Error::Receiver) => return Ok(Discovery::Progress),
                            Err(error) => return Err(error),
                        };
                        if !parent
                            .children
                            .after(parent.child_after)
                            .is_some_and(|next| {
                                next.ordinal == edge.ordinal && next.value == edge.value
                            })
                        {
                            return Ok(Discovery::Progress);
                        }
                        let child = edge.value.get(held)?;
                        if !child
                            .parent
                            .is_some_and(|parent| parent.branch == target && parent.indexed)
                        {
                            return Err(Error::Receiver);
                        }
                        child.admission = Admission::Shut;
                        target.get(held)?.child_after = edge.ordinal;
                        Ok(Discovery::Progress)
                    })?;
                }
            }
        }
        // Published paths are limited to MAX_DEPTH. No longer path is valid.
        Err(Error::Protection)
    }
}
