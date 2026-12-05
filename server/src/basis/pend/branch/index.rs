//! Branch edges with monotonically ordered identities.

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

pub(super) struct ResidentIndex<T, const N: usize> {
    last: u64,
    edges: [Option<Edge<T>>; N],
    // Keep the per-position handoff tags adjacent so each edge avoids word padding.
    states: [EdgeState; N],
}

pub(super) struct Position {
    index: usize,
    pub(super) ordinal: u64,
}

impl<T: Copy + Eq, const N: usize> ResidentIndex<T, N> {
    pub(super) const fn new() -> Self {
        Self {
            last: 0,
            edges: [None; N],
            states: [EdgeState::Registered; N],
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.edges.iter().all(Option::is_none)
    }

    /// Reserve a position behind earlier preparations in the same Turn.
    /// Nothing is published until all participants can commit.
    pub(super) fn prepare_after(&self, earlier: usize) -> Result<Position, super::Error> {
        let index = self
            .edges
            .iter()
            .enumerate()
            .filter_map(|(index, edge)| edge.is_none().then_some(index))
            .nth(earlier)
            .ok_or(super::Error::Capacity)?;
        let distance = u64::try_from(earlier)
            .ok()
            .and_then(|count| count.checked_add(1))
            .ok_or(super::Error::Exhausted)?;
        let ordinal = self
            .last
            .checked_add(distance)
            .ok_or(super::Error::Exhausted)?;
        Ok(Position { index, ordinal })
    }

    pub(super) fn insert(&mut self, position: Position, value: T) -> u64 {
        assert!(self.edges[position.index].is_none());
        assert_eq!(self.last.checked_add(1), Some(position.ordinal));
        self.last = position.ordinal;
        self.states[position.index] = EdgeState::Registered;
        self.edges[position.index] = Some(Edge {
            ordinal: self.last,
            value,
        });
        self.last
    }

    fn position(&self, ordinal: u64, value: T) -> Option<usize> {
        self.edges.iter().position(|slot| {
            slot.is_some_and(|edge| edge.ordinal == ordinal && edge.value == value)
        })
    }

    pub(super) fn state(&self, ordinal: u64, value: T) -> Option<EdgeState> {
        self.position(ordinal, value)
            .map(|index| self.states[index])
    }

    pub(super) fn hand_off(&mut self, ordinal: u64, value: T) {
        let index = self
            .position(ordinal, value)
            .expect("validated original edge under the same Turn");
        assert!(self.states[index] == EdgeState::Registered);
        self.states[index] = EdgeState::HandedOff;
    }

    pub(super) fn remove_exact(&mut self, ordinal: u64, value: T) -> bool {
        for slot in &mut self.edges {
            if slot.is_some_and(|edge| edge.ordinal == ordinal && edge.value == value) {
                *slot = None;
                return true;
            }
        }
        false
    }

    /// Visit the next matching edge, wrapping after the last ordinal. The
    /// cursor selects work and advances even when its later handoff is Busy.
    /// Each lane inspects at most N prepaid positions including vacant ones.
    pub(super) fn next(&self, cursor: &mut u64, state: EdgeState) -> Option<Edge<T>> {
        let edge = self
            .edges
            .iter()
            .zip(&self.states)
            .filter(|(_, phase)| **phase == state)
            .filter_map(|(edge, _)| edge.as_ref())
            .min_by_key(|edge| (edge.ordinal <= *cursor, edge.ordinal))
            .copied()?;
        *cursor = edge.ordinal;
        Some(edge)
    }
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

pub(super) struct Chain {
    head: Option<Material>,
    count: u8,
    last: u64,
}

impl Chain {
    const EMPTY: Self = Self {
        head: None,
        count: 0,
        last: 0,
    };

    fn find(&self, ordinal: u64, target: Target) -> Option<&EdgeMaterial> {
        let mut next = self.head.as_ref();
        while let Some(material) = next {
            let edge = material.get();
            if edge.edge.ordinal == ordinal && edge.edge.value == target {
                return Some(edge);
            }
            next = edge.next.as_ref();
        }
        None
    }

    fn find_mut(&mut self, ordinal: u64, target: Target) -> Option<&mut EdgeMaterial> {
        let mut next = self.head.as_mut();
        while let Some(material) = next {
            let edge = material.get_mut();
            if edge.edge.ordinal == ordinal && edge.edge.value == target {
                return Some(edge);
            }
            next = edge.next.as_mut();
        }
        None
    }

    fn remove(&mut self, ordinal: u64, target: Target) -> Option<Material> {
        let mut link = &mut self.head;
        loop {
            let edge = &link.as_ref()?.get().edge;
            if edge.ordinal == ordinal && edge.value == target {
                let mut removed = link.take().expect("original edge");
                *link = removed.get_mut().next.take();
                self.count -= 1;
                return Some(removed);
            }
            link = &mut link.as_mut().expect("original edge").get_mut().next;
        }
    }
}

/// A resident grant still uses its original prepaid positions during the
/// migration. A supplied node instead owns only the actual edge claims.
/// There is never a second index for the same relationship.
pub(super) enum Index<T, const N: usize> {
    Resident(ResidentIndex<T, N>),
    Supplied(Chain),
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

impl<T: Relation, const N: usize> Index<T, N> {
    pub(super) const fn new(supplied: bool) -> Self {
        if supplied {
            Self::Supplied(Chain::EMPTY)
        } else {
            Self::Resident(ResidentIndex::new())
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        match self {
            Self::Resident(index) => index.is_empty(),
            Self::Supplied(chain) => chain.head.is_none(),
        }
    }

    pub(super) fn prepare(&self) -> Result<Position, super::Error> {
        self.prepare_after(0)
    }

    pub(super) fn prepare_after(&self, earlier: usize) -> Result<Position, super::Error> {
        match self {
            Self::Resident(index) => index.prepare_after(earlier),
            Self::Supplied(chain) => {
                let index = usize::from(chain.count)
                    .checked_add(earlier)
                    .ok_or(super::Error::Capacity)?;
                if index >= N {
                    return Err(super::Error::Capacity);
                }
                let distance = u64::try_from(earlier)
                    .ok()
                    .and_then(|count| count.checked_add(1))
                    .ok_or(super::Error::Exhausted)?;
                let ordinal = chain
                    .last
                    .checked_add(distance)
                    .ok_or(super::Error::Exhausted)?;
                Ok(Position { index, ordinal })
            }
        }
    }

    pub(super) fn insert(
        &mut self,
        position: Position,
        value: T,
        material: Option<Material>,
    ) -> u64 {
        match self {
            Self::Resident(index) => {
                assert!(material.is_none());
                index.insert(position, value)
            }
            Self::Supplied(chain) => {
                let mut material = material.expect("preflighted edge material");
                assert_eq!(position.index, usize::from(chain.count));
                assert_eq!(chain.last.checked_add(1), Some(position.ordinal));
                assert_eq!(material.get().edge.ordinal, position.ordinal);
                assert!(material.get().edge.value == value.target());
                material.get_mut().next = chain.head.take();
                chain.head = Some(material);
                chain.count += 1;
                chain.last = position.ordinal;
                chain.last
            }
        }
    }

    pub(super) fn contains(&self, ordinal: u64, value: T) -> bool {
        self.state(ordinal, value).is_some()
    }

    pub(super) fn state(&self, ordinal: u64, value: T) -> Option<EdgeState> {
        match self {
            Self::Resident(index) => index.state(ordinal, value),
            Self::Supplied(chain) => chain.find(ordinal, value.target()).map(|edge| edge.state),
        }
    }

    pub(super) fn hand_off(&mut self, ordinal: u64, value: T) {
        match self {
            Self::Resident(index) => index.hand_off(ordinal, value),
            Self::Supplied(chain) => {
                let edge = chain
                    .find_mut(ordinal, value.target())
                    .expect("original edge");
                assert!(edge.state == EdgeState::Registered);
                edge.state = EdgeState::HandedOff;
            }
        }
    }

    pub(super) fn remove_exact(&mut self, ordinal: u64, value: T) -> Option<RemovedEdge> {
        match self {
            Self::Resident(index) => index
                .remove_exact(ordinal, value)
                .then_some(RemovedEdge::Resident),
            Self::Supplied(chain) => chain
                .remove(ordinal, value.target())
                .map(RemovedEdge::Supplied),
        }
    }

    pub(super) fn next(&self, cursor: &mut u64, state: EdgeState) -> Option<Edge<T>> {
        match self {
            Self::Resident(index) => index.next(cursor, state),
            Self::Supplied(chain) => {
                let mut next = chain.head.as_ref();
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
                *cursor = edge.ordinal;
                Some(Edge {
                    ordinal: edge.ordinal,
                    value: T::from_target(edge.value).expect("original index kind"),
                })
            }
        }
    }
}
