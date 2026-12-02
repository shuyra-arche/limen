//! Fixed branch edges with monotonically ordered identities.

#[derive(Clone, Copy)]
pub(super) struct Edge<T> {
    #[cfg(any(limen_cooperative, test))]
    pub(super) ordinal: u64,
    pub(super) value: T,
}

pub(super) struct Index<T, const N: usize> {
    #[cfg(any(limen_cooperative, test))]
    last: u64,
    edges: [Option<Edge<T>>; N],
}

#[cfg(any(limen_cooperative, test))]
pub(super) struct Position {
    index: usize,
    ordinal: u64,
}

impl<T: Copy + Eq, const N: usize> Index<T, N> {
    pub(super) const fn new() -> Self {
        Self {
            #[cfg(any(limen_cooperative, test))]
            last: 0,
            edges: [None; N],
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.edges.iter().all(Option::is_none)
    }

    #[cfg(any(limen_cooperative, test))]
    pub(super) fn prepare(&self) -> Result<Position, super::Error> {
        let index = self
            .edges
            .iter()
            .position(Option::is_none)
            .ok_or(super::Error::Capacity)?;
        let ordinal = self.last.checked_add(1).ok_or(super::Error::Exhausted)?;
        Ok(Position { index, ordinal })
    }

    #[cfg(any(limen_cooperative, test))]
    pub(super) fn insert(&mut self, position: Position, value: T) -> u64 {
        assert!(self.edges[position.index].is_none());
        assert_eq!(self.last.checked_add(1), Some(position.ordinal));
        self.last = position.ordinal;
        self.edges[position.index] = Some(Edge {
            ordinal: self.last,
            value,
        });
        self.last
    }

    #[cfg(any(limen_cooperative, test))]
    pub(super) fn contains(&self, ordinal: u64, value: T) -> bool {
        self.edges
            .iter()
            .flatten()
            .any(|edge| edge.ordinal == ordinal && edge.value == value)
    }

    pub(super) fn has(&self, value: T) -> bool {
        self.edges.iter().flatten().any(|edge| edge.value == value)
    }

    pub(super) fn remove(&mut self, value: T) -> bool {
        for slot in &mut self.edges {
            if slot.is_some_and(|edge| edge.value == value) {
                *slot = None;
                return true;
            }
        }
        false
    }

    #[cfg(any(limen_cooperative, test))]
    pub(super) fn remove_exact(&mut self, ordinal: u64, value: T) -> bool {
        for slot in &mut self.edges {
            if slot.is_some_and(|edge| edge.ordinal == ordinal && edge.value == value) {
                *slot = None;
                return true;
            }
        }
        false
    }

    /// One complete pass over the prepaid array, including empty entries.
    #[cfg(any(limen_cooperative, test))]
    pub(super) fn after(&self, after: u64) -> Option<Edge<T>> {
        self.after_through(after, u64::MAX)
    }

    #[cfg(any(limen_cooperative, test))]
    pub(super) fn after_through(&self, after: u64, through: u64) -> Option<Edge<T>> {
        self.edges
            .iter()
            .flatten()
            .filter(|edge| edge.ordinal > after && edge.ordinal <= through)
            .min_by_key(|edge| edge.ordinal)
            .copied()
    }
}
