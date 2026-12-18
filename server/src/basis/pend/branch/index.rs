//! Exact relationship indices and their separately supplied physical edges.

use core::marker::PhantomData;

use crate::utils::{allocator::treaty::pool::Occupied, sync::treaty::TurnAccess};

use super::{PendLocator, UseTarget};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum EdgeState {
    Registered,
    HandedOff,
}

#[derive(Clone, Copy)]
pub(super) struct Edge<T> {
    pub(super) ordinal: u64,
    pub(super) value: T,
}

pub(super) struct Position {
    index: usize,
    pub(super) ordinal: u64,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Target {
    Child(PendLocator),
    Use(UseTarget),
}

// The two real edge kinds share physical storage, not authorization policy.
pub(super) trait Relation: Copy {
    fn target(self) -> Target;
    fn from_target(target: Target) -> Option<Self>;
}

impl Relation for PendLocator {
    fn target(self) -> Target {
        Target::Child(self)
    }

    fn from_target(target: Target) -> Option<Self> {
        match target {
            Target::Child(child) => Some(child),
            Target::Use(_) => None,
        }
    }
}

impl Relation for UseTarget {
    fn target(self) -> Target {
        Target::Use(self)
    }

    fn from_target(target: Target) -> Option<Self> {
        match target {
            Target::Use(target) => Some(target),
            Target::Child(_) => None,
        }
    }
}

/// Physical material for one accepted Child or Use relationship. The
/// original parent index owns its occupied token and successor.
pub struct EdgeMaterial {
    edge: Edge<Target>,
    state: EdgeState,
    next: Option<Material>,
}

type Material = Occupied<'static, 'static, EdgeMaterial>;

impl EdgeMaterial {
    pub(super) fn new<T: Relation>(position: &Position, value: T) -> Self {
        Self {
            edge: Edge {
                ordinal: position.ordinal,
                value: value.target(),
            },
            state: EdgeState::Registered,
            next: None,
        }
    }
}

/// The logical index owns issuance order and each actual pooled relation.
pub(super) struct Index<T, const N: usize> {
    head: Option<Material>,
    count: u8,
    last: u64,
    target: PhantomData<fn() -> T>,
}

impl<T: Relation, const N: usize> Index<T, N> {
    pub(super) const fn new() -> Self {
        Self {
            head: None,
            count: 0,
            last: 0,
            target: PhantomData,
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.count == 0
    }
}

pub(super) struct RemovedEdge(Material);

impl RemovedEdge {
    /// Requires the original pool protection checked before unlinking.
    pub(super) fn release(self, held: &mut TurnAccess<'_>) {
        assert!(self.0.get().next.is_none());
        assert!(self.0.release_trivial_held(held).is_ok());
    }
}

impl<T: Relation, const N: usize> Index<T, N> {
    pub(super) fn prepare(&self) -> Result<Position, super::Error> {
        self.prepare_after(0)
    }

    pub(super) fn prepare_after(&self, earlier: usize) -> Result<Position, super::Error> {
        let count = usize::from(self.count)
            .checked_add(earlier)
            .ok_or(super::Error::Capacity)?;
        if count >= N {
            return Err(super::Error::Capacity);
        }
        let index = count;
        let distance = u64::try_from(earlier)
            .ok()
            .and_then(|count| count.checked_add(1))
            .ok_or(super::Error::OrdinalExhausted)?;
        let ordinal = self
            .last
            .checked_add(distance)
            .ok_or(super::Error::OrdinalExhausted)?;
        Ok(Position { index, ordinal })
    }

    pub(super) fn insert(&mut self, position: Position, value: T, mut material: Material) -> u64 {
        assert!(usize::from(self.count) < N);
        assert_eq!(self.last.checked_add(1), Some(position.ordinal));
        assert_eq!(position.index, usize::from(self.count));
        assert_eq!(material.get().edge.ordinal, position.ordinal);
        assert!(material.get().edge.value == value.target());
        material.get_mut().next = self.head.take();
        self.head = Some(material);
        self.count += 1;
        self.last = position.ordinal;
        position.ordinal
    }

    /// Within this original index each successful issue strictly advances
    /// last, including after removal of the final edge. A target cannot
    /// change while its ordinal is retained.
    pub(super) fn lookup(&self, ordinal: u64) -> Option<(T, EdgeState)> {
        let mut next = self.head.as_ref();
        while let Some(material) = next {
            let entry = material.get();
            if entry.edge.ordinal == ordinal {
                return Some((
                    T::from_target(entry.edge.value).expect("original index kind"),
                    entry.state,
                ));
            }
            next = entry.next.as_ref();
        }
        None
    }

    fn link(&mut self, ordinal: u64) -> Option<&mut Option<Material>> {
        let mut link = &mut self.head;
        loop {
            if link.as_ref()?.get().edge.ordinal == ordinal {
                return Some(link);
            }
            link = &mut link.as_mut()?.get_mut().next;
        }
    }

    /// A handoff requires the exact target check under this same Turn.
    pub(super) fn hand_off(&mut self, ordinal: u64) {
        let edge = self
            .link(ordinal)
            .and_then(Option::as_mut)
            .expect("original edge")
            .get_mut();
        assert!(edge.state == EdgeState::Registered);
        edge.state = EdgeState::HandedOff;
    }

    /// An accepted use owns its ordinal. For a child the joint Turn
    /// additionally checks both endpoints before either is detached.
    pub(super) fn remove(&mut self, ordinal: u64) -> Option<RemovedEdge> {
        let link = self.link(ordinal)?;
        let mut removed = link.take().expect("original edge");
        *link = removed.get_mut().next.take();
        self.count -= 1;
        Some(RemovedEdge(removed))
    }

    /// Visit the next exact ordinal, with wraparound. The physical scan is
    /// bounded by the original local quota.
    pub(super) fn next(&self, cursor: &mut u64, state: EdgeState) -> Option<Edge<T>> {
        let mut next = self.head.as_ref();
        let mut best: Option<Edge<Target>> = None;
        while let Some(material) = next {
            let entry = material.get();
            let edge = entry.edge;
            if entry.state == state
                && best.is_none_or(|best| {
                    (edge.ordinal <= *cursor, edge.ordinal)
                        < (best.ordinal <= *cursor, best.ordinal)
                })
            {
                best = Some(edge);
            }
            next = entry.next.as_ref();
        }
        let best = best?;
        let edge = Edge {
            ordinal: best.ordinal,
            value: T::from_target(best.value).expect("original index kind"),
        };
        *cursor = edge.ordinal;
        Some(edge)
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/pend/index.rs"]
mod tests;
