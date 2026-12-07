//! Exact relationship indices and their separately supplied physical edges.

use core::marker::PhantomData;

use crate::metal::{memory::allocator::treaty::pool::Occupied, sync::treaty::TurnAccess};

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
pub(super) trait Relation: Copy + Eq {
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

    pub(super) fn access(&mut self) -> Access<'_, T, N> {
        Access { index: self }
    }
}

/// A scoped view of the actual index and its original physical supply, under
/// the same Node Turn. It does not create another relation or retain a lock.
pub(super) struct Access<'a, T, const N: usize> {
    index: &'a mut Index<T, N>,
}

pub(super) struct RemovedEdge(Material);

impl RemovedEdge {
    /// Requires the original pool protection checked before unlinking.
    pub(super) fn release(self, held: &mut TurnAccess<'_>) {
        assert!(self.0.get().next.is_none());
        assert!(self.0.release_trivial_held(held).is_ok());
    }
}

impl<T: Relation, const N: usize> Access<'_, T, N> {
    pub(super) fn prepare(&self) -> Result<Position, super::Error> {
        self.prepare_after(0)
    }

    pub(super) fn prepare_after(&self, earlier: usize) -> Result<Position, super::Error> {
        let count = usize::from(self.index.count)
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
            .index
            .last
            .checked_add(distance)
            .ok_or(super::Error::OrdinalExhausted)?;
        Ok(Position { index, ordinal })
    }

    pub(super) fn insert(&mut self, position: Position, value: T, mut material: Material) -> u64 {
        assert!(usize::from(self.index.count) < N);
        assert_eq!(self.index.last.checked_add(1), Some(position.ordinal));
        assert_eq!(position.index, usize::from(self.index.count));
        assert_eq!(material.get().edge.ordinal, position.ordinal);
        assert!(material.get().edge.value == value.target());
        material.get_mut().next = self.index.head.take();
        self.index.head = Some(material);
        self.index.count += 1;
        self.index.last = position.ordinal;
        position.ordinal
    }

    pub(super) fn contains(&self, ordinal: u64, value: T) -> bool {
        self.state(ordinal, value).is_some()
    }

    pub(super) fn state(&self, ordinal: u64, value: T) -> Option<EdgeState> {
        let mut next = self.index.head.as_ref();
        while let Some(material) = next {
            let edge = material.get();
            if edge.edge.ordinal == ordinal && edge.edge.value == value.target() {
                return Some(edge.state);
            }
            next = edge.next.as_ref();
        }
        None
    }

    pub(super) fn hand_off(&mut self, ordinal: u64, value: T) {
        let mut next = self.index.head.as_mut();
        let state = loop {
            let edge = next.expect("original edge").get_mut();
            if edge.edge.ordinal == ordinal && edge.edge.value == value.target() {
                break &mut edge.state;
            }
            next = edge.next.as_mut();
        };
        assert!(*state == EdgeState::Registered);
        *state = EdgeState::HandedOff;
    }

    pub(super) fn remove_exact(&mut self, ordinal: u64, value: T) -> Option<RemovedEdge> {
        let mut link = &mut self.index.head;
        let removed = loop {
            let edge = &link.as_ref()?.get().edge;
            if edge.ordinal == ordinal && edge.value == value.target() {
                let mut removed = link.take().expect("original edge");
                *link = removed.get_mut().next.take();
                break RemovedEdge(removed);
            }
            link = &mut link.as_mut().expect("original edge").get_mut().next;
        };
        self.index.count -= 1;
        Some(removed)
    }

    /// Visit the next exact ordinal, with wraparound. The physical scan is
    /// bounded by the original local quota.
    pub(super) fn next(&self, cursor: &mut u64, state: EdgeState) -> Option<Edge<T>> {
        let mut next = self.index.head.as_ref();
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
