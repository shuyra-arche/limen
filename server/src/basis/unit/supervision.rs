//! Direct supervision edges, prepaid independently at each supervisor record.
use core::cmp::Ordering;

use super::{Error, Pool, Record, Records, State, UnitId};
use crate::metal::{
    identity::treaty::Slot,
    index::{Link, Tree},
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

enum Edge {
    Free(Option<Slot>),
    Member(UnitId),
}

/// Resident index for one supervisor slot, reusable across its generations.
pub struct MemberStorage<const N: usize> {
    edges: [Edge; N],
    links: [Link; N],
}

impl<const N: usize> MemberStorage<N> {
    pub const fn new() -> Self {
        Self {
            edges: [const { Edge::Free(None) }; N],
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
        let mut free = None;
        for (i, edge) in storage.edges.iter_mut().enumerate().rev() {
            *edge = Edge::Free(free);
            free = Slot::new(i);
        }
        self.members = Members::Supplied(MemberIndex {
            tree: Tree::new(&mut storage.links),
            edges: &mut storage.edges,
            free,
        });
        Ok(())
    }
}

pub(super) struct MemberIndex {
    tree: Tree,
    edges: &'static mut [Edge],
    free: Option<Slot>,
}

impl MemberIndex {
    fn id(&self, slot: Slot) -> UnitId {
        match self.edges[slot.index()] {
            Edge::Member(id) => id,
            Edge::Free(_) => unreachable!("indexed member"),
        }
    }
}

pub(super) enum Members {
    Inline(Option<UnitId>),
    Supplied(MemberIndex),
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
            Self::Supplied(index) => index.tree.first().map(|slot| index.id(slot)),
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        match self {
            Self::Inline(id) => id.is_none(),
            Self::Supplied(index) => index.tree.is_empty(),
        }
    }

    pub(super) fn has_capacity(&self) -> bool {
        match self {
            Self::Inline(id) => id.is_none(),
            Self::Supplied(index) => index.free.is_some(),
        }
    }

    pub(super) fn insert(&mut self, id: UnitId) {
        match self {
            Self::Inline(slot) => assert!(slot.replace(id).is_none()),
            Self::Supplied(index) => {
                let slot = index.free.expect("prepaid member edge");
                let insertion = index
                    .tree
                    .prepare(|s| compare(id, index.id(s)))
                    .expect("new child");
                let Edge::Free(next) = index.edges[slot.index()] else {
                    unreachable!("free edge")
                };
                index.edges[slot.index()] = Edge::Member(id);
                index.free = next;
                index.tree.insert(slot, insertion);
            }
        }
    }

    pub(super) fn remove(&mut self, id: UnitId) {
        match self {
            Self::Inline(slot) => assert_eq!(slot.take(), Some(id)),
            Self::Supplied(index) => {
                let slot = index
                    .tree
                    .find(|s| compare(id, index.id(s)))
                    .expect("original direct edge");
                index.tree.remove(slot);
                index.edges[slot.index()] = Edge::Free(index.free);
                index.free = Some(slot);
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
            Self::Supplied(index) => {
                let mut next = match after {
                    None => index.tree.first(),
                    Some(cursor) => index.tree.lower_bound(|s| {
                        if compare(cursor, index.id(s)).is_lt() {
                            Ordering::Less
                        } else {
                            Ordering::Greater
                        }
                    }),
                };
                let mut count = 0;
                for item in output {
                    let Some(slot) = next else { break };
                    *item = Some(index.id(slot));
                    count += 1;
                    next = index.tree.successor(slot);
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
        self.state.acquire(|units| Ok(units.record(unit)?.origin))?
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
            Ok(!matches!(record.state, State::Living(_)) && record.members.is_empty())
        })?
    }
}

impl<Binding: 'static, Material: 'static, Supply> Records<Binding, Material, Supply> {
    pub(crate) fn check_origin(&mut self, origin: Origin) -> Result<(), Error> {
        if let Some(creator) = origin.creator {
            self.require_live(creator)?;
        }
        if let Some(supervisor) = origin.supervisor {
            let parent = self.record(supervisor)?;
            if !matches!(parent.state, State::Living(_)) {
                return Err(Error::NotLive);
            }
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
