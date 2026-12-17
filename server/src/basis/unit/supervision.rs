//! Direct supervision edges, prepaid independently at each supervisor record.
use core::cmp::Ordering;

use super::{Error, Lifecycle, Pool, PoolState, Record, UnitId};
use crate::utils::{
    identity::treaty::Slot,
    index::{
        Link, Tree,
        slots::{Entry, Slots},
    },
};

/// Creation identities are historical values. Neither role grants authority
/// over the child or retains its creator's record.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Origin {
    pub creator: Option<UnitId>,
    pub supervisor: Option<UnitId>,
}

const PAGE_LIMIT: usize = 32;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MemberPage {
    pub count: usize,
    pub has_more: bool,
}

/// Resident index for one supervisor slot, reusable across its generations.
pub struct MemberStorage<const N: usize> {
    edges: [Entry<UnitId>; N],
    links: [Link; N],
}

impl<const N: usize> MemberStorage<N> {
    pub const fn new() -> Self {
        Self {
            edges: [const { Entry::EMPTY }; N],
            links: [Link::EMPTY; N],
        }
    }
}

impl<const N: usize> Default for MemberStorage<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<Binding, Material> Record<Binding, Material> {
    /// Set the direct member quota before establishment. A rejected supply
    /// stays with its owner. Each child occupies one slot through FinishEnd.
    pub fn supply_members<const N: usize>(
        &mut self,
        storage: &'static mut MemberStorage<N>,
    ) -> Result<(), &'static mut MemberStorage<N>> {
        if N == 0
            || Slot::new(N - 1).is_none()
            || self.generation.is_some()
            || !matches!(self.members, Members::Inline(None))
        {
            return Err(storage);
        }
        self.members = Members::Supplied {
            tree: Tree::new(&mut storage.links),
            edges: Slots::new(&mut storage.edges),
        };
        Ok(())
    }
}

pub(super) enum Members {
    Inline(Option<UnitId>),
    Supplied { tree: Tree, edges: Slots<UnitId> },
}

fn compare(left: UnitId, right: UnitId) -> Ordering {
    (left.scope.0, left.slot(), left.generation).cmp(&(
        right.scope.0,
        right.slot(),
        right.generation,
    ))
}

impl Members {
    pub(super) fn first(&self) -> Option<UnitId> {
        match self {
            Self::Inline(id) => *id,
            Self::Supplied { tree, edges } => tree.first().map(|slot| edges[slot]),
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        match self {
            Self::Inline(id) => id.is_none(),
            Self::Supplied { tree, .. } => tree.is_empty(),
        }
    }

    pub(super) fn has_capacity(&self) -> bool {
        match self {
            Self::Inline(id) => id.is_none(),
            Self::Supplied { edges, .. } => edges.vacant().is_some(),
        }
    }

    pub(super) fn insert(&mut self, id: UnitId) {
        match self {
            Self::Inline(slot) => assert!(slot.replace(id).is_none()),
            Self::Supplied { tree, edges } => {
                let slot = edges.vacant().expect("prepaid member edge");
                let insertion = tree.prepare(|s| compare(id, edges[s])).expect("new child");
                edges.insert(slot, id);
                tree.insert(slot, insertion);
            }
        }
    }

    pub(super) fn remove(&mut self, id: UnitId) {
        match self {
            Self::Inline(slot) => assert_eq!(slot.take(), Some(id)),
            Self::Supplied { tree, edges } => {
                let slot = tree
                    .find(|s| compare(id, edges[s]))
                    .expect("original direct edge");
                tree.remove(slot);
                assert_eq!(edges.remove(slot), id);
            }
        }
    }

    pub(super) fn page(
        &self,
        after: Option<UnitId>,
        output: &mut [Option<UnitId>],
    ) -> Result<MemberPage, Error> {
        if !(1..=PAGE_LIMIT).contains(&output.len()) {
            return Err(Error::PageSize);
        }
        output.fill(None);
        match self {
            Self::Inline(slot) => {
                output[0] =
                    slot.filter(|id| after.is_none_or(|cursor| compare(*id, cursor).is_gt()));
                Ok(MemberPage {
                    count: usize::from(output[0].is_some()),
                    has_more: false,
                })
            }
            Self::Supplied { tree, edges } => {
                let mut next = match after {
                    None => tree.first(),
                    Some(cursor) => tree.lower_bound(|s| {
                        if compare(cursor, edges[s]).is_lt() {
                            Ordering::Less
                        } else {
                            Ordering::Greater
                        }
                    }),
                };
                let mut count = 0;
                for item in output {
                    let Some(slot) = next else { break };
                    *item = Some(edges[slot]);
                    count += 1;
                    next = tree.successor(slot);
                }
                Ok(MemberPage {
                    count,
                    has_more: next.is_some(),
                })
            }
        }
    }
}

impl<Binding: 'static, Material: 'static, Supply> Pool<Binding, Material, Supply> {
    pub fn origin(&self, unit: UnitId) -> Result<Origin, Error> {
        self.state.acquire(|units| Ok(units.unit(unit)?.origin))?
    }

    /// Sample the first outstanding direct member.
    pub fn member(&self, supervisor: UnitId) -> Result<Option<UnitId>, Error> {
        self.state
            .acquire(|units| Ok(units.record(supervisor)?.members.first()))?
    }

    /// Copy a page of direct members strictly after the supplied identity.
    pub fn members(
        &self,
        supervisor: UnitId,
        after: Option<UnitId>,
        output: &mut [Option<UnitId>],
    ) -> Result<MemberPage, Error> {
        self.state
            .acquire(|units| units.members(supervisor, after, output))?
    }

    /// Closing admission at BeginEnd and settling the last direct edge are
    /// independent of publishing the supervisor's own End.
    pub fn drained(&self, supervisor: UnitId) -> Result<bool, Error> {
        self.state.acquire(|units| {
            let record = units.record(supervisor)?;
            Ok(record.unit()?.lifecycle() != Lifecycle::Living && record.members.is_empty())
        })?
    }
}

impl<Binding: 'static, Material: 'static, Supply> PoolState<Binding, Material, Supply> {
    pub(crate) fn check_origin(&mut self, origin: Origin) -> Result<(), Error> {
        if let Some(creator) = origin.creator {
            self.require_live(creator)?;
        }
        if let Some(supervisor) = origin.supervisor {
            let parent = self.record(supervisor)?;
            parent.unit()?.living()?;
            if !parent.members.has_capacity() {
                return Err(Error::Capacity);
            }
        }
        Ok(())
    }

    pub(crate) fn members(
        &mut self,
        supervisor: UnitId,
        after: Option<UnitId>,
        output: &mut [Option<UnitId>],
    ) -> Result<MemberPage, Error> {
        self.record(supervisor)?.members.page(after, output)
    }
}
