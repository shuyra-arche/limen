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

/// Physical prepaid positions of a resident supplier. No independent ordinal
/// or logical capacity ledger lives here.
pub(super) struct Slots<T, const N: usize> {
    edges: [Option<Edge<T>>; N],
    states: [EdgeState; N],
}

impl<T: Copy + Eq, const N: usize> Slots<T, N> {
    pub(super) const fn new() -> Self {
        Self {
            edges: [None; N],
            states: [EdgeState::Registered; N],
        }
    }

    fn position(&self, ordinal: u64, value: T) -> Option<usize> {
        self.edges.iter().position(|slot| {
            slot.is_some_and(|edge| edge.ordinal == ordinal && edge.value == value)
        })
    }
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

/// The common logical index owns issuance order and the number of live
/// relations. Only an actual pooled relationship contributes a chain token.
/// Resident physical positions are supplied separately by its record owner.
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

    pub(super) fn access<'a>(&'a mut self, slots: Option<&'a mut Slots<T, N>>) -> Access<'a, T, N> {
        Access { index: self, slots }
    }
}

/// A scoped view of the actual index and its original physical supply, under
/// the same Node Turn. It does not create another relation or retain a lock.
pub(super) struct Access<'a, T, const N: usize> {
    index: &'a mut Index<T, N>,
    slots: Option<&'a mut Slots<T, N>>,
}

pub(super) enum RemovedEdge {
    Resident,
    Supplied(Material),
}

impl RemovedEdge {
    /// Requires the original pool protection checked before unlinking.
    pub(super) fn release(self, held: &mut TurnAccess<'_>) {
        if let Self::Supplied(material) = self {
            assert!(material.get().next.is_none());
            assert!(material.release_trivial_held(held).is_ok());
        }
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
        let index = match &self.slots {
            Some(slots) => slots
                .edges
                .iter()
                .enumerate()
                .filter_map(|(index, edge)| edge.is_none().then_some(index))
                .nth(earlier)
                .ok_or(super::Error::Capacity)?,
            None => count,
        };
        let distance = u64::try_from(earlier)
            .ok()
            .and_then(|count| count.checked_add(1))
            .ok_or(super::Error::Exhausted)?;
        let ordinal = self
            .index
            .last
            .checked_add(distance)
            .ok_or(super::Error::Exhausted)?;
        Ok(Position { index, ordinal })
    }

    pub(super) fn insert(
        &mut self,
        position: Position,
        value: T,
        material: Option<Material>,
    ) -> u64 {
        assert!(usize::from(self.index.count) < N);
        assert_eq!(self.index.last.checked_add(1), Some(position.ordinal));
        match self.slots.as_deref_mut() {
            Some(slots) => {
                assert!(material.is_none());
                assert!(self.index.head.is_none());
                assert!(slots.edges[position.index].is_none());
                slots.states[position.index] = EdgeState::Registered;
                slots.edges[position.index] = Some(Edge {
                    ordinal: position.ordinal,
                    value,
                });
            }
            None => {
                let mut material = material.expect("preflighted edge material");
                assert_eq!(position.index, usize::from(self.index.count));
                assert_eq!(material.get().edge.ordinal, position.ordinal);
                assert!(material.get().edge.value == value.target());
                material.get_mut().next = self.index.head.take();
                self.index.head = Some(material);
            }
        }
        self.index.count += 1;
        self.index.last = position.ordinal;
        position.ordinal
    }

    pub(super) fn contains(&self, ordinal: u64, value: T) -> bool {
        self.state(ordinal, value).is_some()
    }

    pub(super) fn state(&self, ordinal: u64, value: T) -> Option<EdgeState> {
        if let Some(slots) = &self.slots {
            return slots.position(ordinal, value).map(|at| slots.states[at]);
        }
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
        let state = if let Some(slots) = self.slots.as_deref_mut() {
            let at = slots.position(ordinal, value).expect("original edge");
            &mut slots.states[at]
        } else {
            let mut next = self.index.head.as_mut();
            loop {
                let edge = next.expect("original edge").get_mut();
                if edge.edge.ordinal == ordinal && edge.edge.value == value.target() {
                    break &mut edge.state;
                }
                next = edge.next.as_mut();
            }
        };
        assert!(*state == EdgeState::Registered);
        *state = EdgeState::HandedOff;
    }

    pub(super) fn remove_exact(&mut self, ordinal: u64, value: T) -> Option<RemovedEdge> {
        let removed = if let Some(slots) = self.slots.as_deref_mut() {
            let at = slots.position(ordinal, value)?;
            slots.edges[at] = None;
            RemovedEdge::Resident
        } else {
            let mut link = &mut self.index.head;
            loop {
                let edge = &link.as_ref()?.get().edge;
                if edge.ordinal == ordinal && edge.value == value.target() {
                    let mut removed = link.take().expect("original edge");
                    *link = removed.get_mut().next.take();
                    break RemovedEdge::Supplied(removed);
                }
                link = &mut link.as_mut().expect("original edge").get_mut().next;
            }
        };
        self.index.count -= 1;
        Some(removed)
    }

    /// Visit the next exact ordinal, with wraparound. The physical scan is
    /// bounded by the original local quota for either actual supply.
    pub(super) fn next(&self, cursor: &mut u64, state: EdgeState) -> Option<Edge<T>> {
        let edge = if let Some(slots) = &self.slots {
            slots
                .edges
                .iter()
                .zip(&slots.states)
                .filter(|(_, phase)| **phase == state)
                .filter_map(|(edge, _)| edge.as_ref())
                .min_by_key(|edge| (edge.ordinal <= *cursor, edge.ordinal))
                .copied()?
        } else {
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
            let edge = best?;
            Edge {
                ordinal: edge.ordinal,
                value: T::from_target(edge.value).expect("original index kind"),
            }
        };
        *cursor = edge.ordinal;
        Some(edge)
    }
}
