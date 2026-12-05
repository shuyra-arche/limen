//! Fixed branch edges with monotonically ordered identities.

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

pub(super) struct Index<T, const N: usize> {
    last: u64,
    edges: [Option<Edge<T>>; N],
    // Keep the per-position handoff tags adjacent so each edge avoids word padding.
    states: [EdgeState; N],
}

pub(super) struct Position {
    index: usize,
    pub(super) ordinal: u64,
}

impl<T: Copy + Eq, const N: usize> Index<T, N> {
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

    pub(super) fn prepare(&self) -> Result<Position, super::Error> {
        self.prepare_after(0)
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

    pub(super) fn contains(&self, ordinal: u64, value: T) -> bool {
        self.position(ordinal, value).is_some()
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
