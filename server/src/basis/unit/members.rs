//! Direct supervision edges, prepaid independently at each supervisor record.
use core::cmp::Ordering;

use super::{Error, Record, UnitId};
use crate::metal::{
    identity::treaty::Slot,
    index::{Link, Tree},
};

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
