//! Bounded discovery. Resource owners settle their own accepted effects.

use core::any::TypeId;

use crate::metal::identity::treaty::Slot as IdentitySlot;

use super::*;

/// The resource owner's exact generational identity. Its type and original
/// scope identify which owner must interpret it and settle the use.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct UseTarget {
    kind: TypeId,
    scope: usize,
    scope_generation: Generation,
    slot: IdentitySlot,
    generation: Generation,
}

impl UseTarget {
    pub(crate) fn new<K: 'static>(
        scope: usize,
        scope_generation: Generation,
        slot: IdentitySlot,
        generation: Generation,
    ) -> Self {
        Self {
            kind: TypeId::of::<K>(),
            scope,
            scope_generation,
            slot,
            generation,
        }
    }

    pub(crate) fn identity<K: 'static>(
        self,
        scope: usize,
        scope_generation: Generation,
    ) -> Option<(IdentitySlot, Generation)> {
        (self.kind == TypeId::of::<K>()
            && self.scope == scope
            && self.scope_generation == scope_generation)
            .then_some((self.slot, self.generation))
    }
}

/// Exact original registration kept by the resource owner. Copied locators
/// do not retain another edge or advance discovery.
pub(crate) struct Registration<Permit: 'static> {
    branch: Authority<Permit>,
    ordinal: u64,
    target: UseTarget,
}

pub(crate) struct PreparedUse<Permit: 'static> {
    branch: Authority<Permit>,
    position: index::Position,
    target: UseTarget,
}

impl<Permit: Copy> PreparedUse<Permit> {
    pub(crate) fn publish(self, held: &mut TurnAccess<'_>) -> Registration<Permit> {
        let record = self.branch.record(held).expect("preflighted branch");
        let ordinal = record.uses.insert(self.position, self.target);
        Registration {
            branch: self.branch,
            ordinal,
            target: self.target,
        }
    }
}

impl<Permit> Copy for Registration<Permit> {}

impl<Permit> Clone for Registration<Permit> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<Permit> PartialEq for Registration<Permit> {
    fn eq(&self, other: &Self) -> bool {
        self.branch == other.branch && self.ordinal == other.ordinal && self.target == other.target
    }
}

impl<Permit> Eq for Registration<Permit> {}

impl<Permit: Copy> Registration<Permit> {
    pub(crate) fn target(self) -> UseTarget {
        self.target
    }

    pub(crate) fn plan_branch(self, plan: &mut TurnPlan<'_, '_>) {
        self.branch.position.plan(plan);
    }

    pub(crate) fn plan_admission(self, plan: &mut TurnPlan<'_, '_>) {
        let _ = self.branch.plan_chain(plan);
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
    ) -> Result<PreparedUse<Permit>, Error> {
        self.check_admission(held)?;
        self.branch.prepare_use(held, target)
    }

    pub(crate) fn unregister(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        if !self.registered(held)? {
            return Err(Error::Receiver);
        }
        assert!(self.branch.record(held)?.uses.remove(self.target));
        Ok(())
    }

    fn registered(self, held: &mut TurnAccess<'_>) -> Result<bool, Error> {
        Ok(self
            .branch
            .record(held)?
            .uses
            .contains(self.ordinal, self.target))
    }

    /// Check in a joint Turn before asking the exact resource to take over.
    pub(crate) fn check_handoff(self, held: &mut TurnAccess<'_>) -> Result<bool, Error> {
        let record = self.branch.record(held)?;
        if record.root.get(self.branch.generation)?.check_open() != Err(Error::Revoked) {
            return Err(Error::Protection);
        }
        Ok(record
            .uses
            .after(record.use_after)
            .is_some_and(|edge| edge.ordinal == self.ordinal && edge.value == self.target))
    }

    /// Call after the original resource has durably taken over in this Turn.
    pub(crate) fn acknowledge_handoff(self, held: &mut TurnAccess<'_>) {
        let record = self.branch.record(held).expect("held original branch");
        let original = record
            .uses
            .after(record.use_after)
            .expect("original use edge");
        assert_eq!(original.ordinal, self.ordinal);
        assert_eq!(original.value, self.target);
        record.use_after = self.ordinal;
    }
}

impl<Permit: Copy> Authority<Permit> {
    fn prepare_use(
        self,
        held: &mut TurnAccess<'_>,
        target: UseTarget,
    ) -> Result<PreparedUse<Permit>, Error> {
        let position = self.record(held)?.uses.prepare()?;
        Ok(PreparedUse {
            branch: self,
            position,
            target,
        })
    }
}

impl<Permit: Copy> RootHolding<Permit> {
    pub(crate) fn register_use(
        self,
        held: &mut TurnAccess<'_>,
        target: UseTarget,
    ) -> Result<Registration<Permit>, Error> {
        self.resolve(held)?;
        Ok(self.0.authority.prepare_use(held, target)?.publish(held))
    }
}

pub(crate) enum Discovery<Permit: 'static> {
    Progress,
    Use(Registration<Permit>),
    Scanned,
}

enum Candidate<Permit: 'static> {
    Child(index::Edge<Authority<Permit>>),
    Use(index::Edge<UseTarget>),
    None,
}

impl<Permit: Copy> RootRevoker<Permit> {
    /// One invocation scans at most one fixed child and use index and
    /// validates at most one handoff. An unacknowledged use remains visible.
    pub(crate) fn discover(&self, mode: TurnMode) -> Result<Discovery<Permit>, Error> {
        let target = self.target;
        let candidate = target.position.0.acquire(|state| {
            if state.record.root.get(target.generation)?.check_open() != Err(Error::Revoked) {
                return Err(Error::Protection);
            }
            let record = &state.record;
            Ok(record.children.after(record.child_after).map_or_else(
                || {
                    record
                        .uses
                        .after(record.use_after)
                        .map_or(Candidate::None, Candidate::Use)
                },
                Candidate::Child,
            ))
        })??;
        let edge = match candidate {
            Candidate::None => return Ok(Discovery::Scanned),
            Candidate::Use(edge) => {
                return Ok(Discovery::Use(Registration {
                    branch: target,
                    ordinal: edge.ordinal,
                    target: edge.value,
                }));
            }
            Candidate::Child(edge) => edge,
        };
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        target.position.plan(&mut plan);
        edge.value.position.plan(&mut plan);
        plan.acquire(mode, |held| {
            let parent = target.record(held)?;
            if parent.child_after >= edge.ordinal
                || !parent.children.contains(edge.ordinal, edge.value)
            {
                // Another worker advanced or reclaimed this exact edge.
                return Ok(Discovery::Progress);
            }
            let child = edge.value.record(held)?;
            if child.parent != Some(target) {
                return Err(Error::Receiver);
            }
            child.root.get_mut(edge.value.generation)?.shut();
            target.record(held)?.child_after = edge.ordinal;
            Ok(Discovery::Progress)
        })?
    }
}

impl<Permit: Copy> RootSlot<Permit> {
    /// Recover only an already closed branch. No fresh revocation right
    /// can be constructed by looking up resident work.
    pub fn resume_revocation(&'static self) -> Result<Option<RootRevoker<Permit>>, Error> {
        self.0.acquire(|state| {
            let Some(generation) = state.record.root.generation else {
                return Ok(None);
            };
            let Some(root) = state.record.root.record.as_ref() else {
                return Ok(None);
            };
            if root.check_open().is_ok() {
                return Ok(None);
            }
            let target = Authority {
                position: self,
                generation,
                depth: state.record.parent.map_or(1, |parent| parent.depth + 1),
            };
            Ok(Some(RootRevoker {
                target,
                authority: target,
            }))
        })?
    }
}
