//! Prepaid positions for records whose owner already issues their identity.
//! A physical slot alone is valid only under continuous owner protection.
//! Rediscovery must check the retained identity before changing the record.

use super::{Insertion, Link, Tree};
use crate::utils::identity::treaty::Slot;
use core::{
    cmp::Ordering,
    mem,
    ops::{Index, IndexMut},
};

enum Entry<T> {
    Free(Option<Slot>),
    Occupied(T),
}

impl<T> Entry<T> {
    const EMPTY: Self = Self::Free(None);
}

/// The record type fixes the destination. An infallible, nonempty
/// consumer may require every position to be addressable at construction.
/// Other owners check their actual quota when installing the supply.
pub struct Supply<T, const N: usize, const EXACT: bool = false>([Entry<T>; N]);

impl<T, const N: usize, const EXACT: bool> Supply<T, N, EXACT> {
    pub const fn new() -> Self {
        const { assert!(!EXACT || (N != 0 && Slot::new(N - 1).is_some())) }
        Self([const { Entry::EMPTY }; N])
    }

    pub(crate) const fn slots<const INLINE: usize>(&'static mut self) -> Slots<T, INLINE> {
        Slots::new(&mut self.0)
    }
}

impl<T, const N: usize, const EXACT: bool> Default for Supply<T, N, EXACT> {
    fn default() -> Self {
        Self::new()
    }
}

/// The record itself supplies the ordering key. Every position has
/// exactly one intrusive link under the same owner's protection.
pub struct OrderedSupply<T, const N: usize> {
    positions: Supply<T, N>,
    links: [Link; N],
}

impl<T, const N: usize> OrderedSupply<T, N> {
    pub const fn new() -> Self {
        Self {
            positions: Supply::new(),
            links: [Link::EMPTY; N],
        }
    }

    pub(crate) fn unoccupied(&self, accepts_next: impl Fn(Option<Slot>) -> bool) -> bool {
        self.positions
            .0
            .iter()
            .all(|entry| matches!(entry, Entry::Free(next) if accepts_next(*next)))
            && self.links.iter().all(|link| *link == Link::EMPTY)
    }

    pub(crate) fn indexed(&'static mut self) -> Ordered<T> {
        Ordered {
            records: self.positions.slots(),
            tree: Tree::new(&mut self.links),
        }
    }
}

impl<T, const N: usize> Default for OrderedSupply<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

/// Physical storage alone does not prescribe the owner's indexing policy.
/// Both supplied and embedded positions remain in the same original extent.
pub(crate) enum Storage<T: 'static, const N: usize> {
    Embedded([T; N]),
    Supplied(&'static mut [T]),
}

impl<T, const N: usize> AsRef<[T]> for Storage<T, N> {
    fn as_ref(&self) -> &[T] {
        match self {
            Self::Embedded(entries) => entries,
            Self::Supplied(entries) => entries,
        }
    }
}

impl<T, const N: usize> AsMut<[T]> for Storage<T, N> {
    fn as_mut(&mut self) -> &mut [T] {
        match self {
            Self::Embedded(entries) => entries,
            Self::Supplied(entries) => entries,
        }
    }
}

/// Both storage forms reuse the most recently returned position first.
pub(crate) struct Slots<T: 'static, const N: usize = 0> {
    storage: Storage<Entry<T>, N>,
    free: Option<Slot>,
    occupied: usize,
}

impl<T, const N: usize> Slots<T, N> {
    const fn new(entries: &'static mut [Entry<T>]) -> Self {
        let free = Self::link(entries);
        Self {
            storage: Storage::Supplied(entries),
            free,
            occupied: 0,
        }
    }

    pub(crate) const fn embedded() -> Self {
        let mut entries = [const { Entry::EMPTY }; N];
        let free = Self::link(&mut entries);
        Self {
            storage: Storage::Embedded(entries),
            free,
            occupied: 0,
        }
    }

    // A supplier can provide more space than the owner's Slot namespace.
    // Only the addressable prefix participates in the free chain. Keep
    // the full extent for bounded discovery by physical position.
    const fn link(entries: &mut [Entry<T>]) -> Option<Slot> {
        let mut free = None;
        let mut i = entries.len();
        while i != 0 {
            i -= 1;
            let Entry::Free(next) = &mut entries[i] else {
                panic!("fresh slot storage");
            };
            *next = free;
            free = Slot::new(i);
        }
        free
    }

    pub(crate) fn capacity(&self) -> usize {
        self.storage.as_ref().len()
    }

    pub(crate) fn len(&self) -> usize {
        self.occupied
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.occupied == 0
    }

    /// Only after the owner of a weak index has retired. Linear material
    /// cannot be discarded through this operation.
    pub(crate) fn clear(&mut self)
    where
        T: Copy,
    {
        let mut free = None;
        for (i, entry) in self.storage.as_mut().iter_mut().enumerate().rev() {
            *entry = Entry::Free(free);
            free = Slot::new(i);
        }
        self.free = free;
        self.occupied = 0;
    }

    pub(crate) fn vacant(&self) -> Option<Slot> {
        self.free
    }

    pub(crate) fn at(&self, slot: Slot) -> Option<&T> {
        match self.storage.as_ref().get(slot.index())? {
            Entry::Occupied(value) => Some(value),
            Entry::Free(_) => None,
        }
    }

    pub(crate) fn at_mut(&mut self, slot: Slot) -> Option<&mut T> {
        match self.storage.as_mut().get_mut(slot.index())? {
            Entry::Occupied(value) => Some(value),
            Entry::Free(_) => None,
        }
    }

    pub(crate) fn insert(&mut self, slot: Slot, value: T) {
        assert_eq!(self.free, Some(slot));
        let entry = &mut self.storage.as_mut()[slot.index()];
        let Entry::Free(next) = *entry else {
            unreachable!("preflighted free position");
        };
        *entry = Entry::Occupied(value);
        self.free = next;
        self.occupied += 1;
    }

    pub(crate) fn remove(&mut self, slot: Slot) -> T {
        let free = self.free;
        let entry = &mut self.storage.as_mut()[slot.index()];
        let Entry::Occupied(value) = mem::replace(entry, Entry::Free(free)) else {
            unreachable!("original occupied position");
        };
        self.free = Some(slot);
        self.occupied -= 1;
        value
    }
}

impl<T, const N: usize> Index<Slot> for Slots<T, N> {
    type Output = T;

    fn index(&self, slot: Slot) -> &T {
        self.at(slot).expect("indexed member")
    }
}

impl<T, const N: usize> IndexMut<Slot> for Slots<T, N> {
    fn index_mut(&mut self, slot: Slot) -> &mut T {
        self.at_mut(slot).expect("indexed member")
    }
}

/// An occupied position and its ordering link enter and leave together.
/// The owner checks scopes, quotas and the exact identity under its Turn.
/// All comparisons consult the original record in place.
pub(crate) struct Ordered<T: 'static> {
    records: Slots<T>,
    tree: Tree,
}

impl<T> Ordered<T> {
    pub(crate) fn records(&self) -> &Slots<T> {
        &self.records
    }

    /// Only non-key fields may change while the position is indexed.
    pub(crate) fn at_mut(&mut self, slot: Slot) -> Option<&mut T> {
        self.records.at_mut(slot)
    }

    pub(crate) fn prepare(&self, mut compare: impl FnMut(&T) -> Ordering) -> Result<Insertion, ()> {
        self.tree.prepare(|slot| compare(&self.records[slot]))
    }

    /// The caller checked this exact key and position in the current
    /// Turn, without an intervening insertion or removal.
    pub(crate) fn insert(&mut self, slot: Slot, position: Insertion, value: T) {
        self.records.insert(slot, value);
        self.tree.insert(slot, position);
    }

    pub(crate) fn remove(&mut self, slot: Slot) -> T {
        self.tree.remove(slot);
        self.records.remove(slot)
    }

    pub(crate) fn find(&self, mut compare: impl FnMut(&T) -> Ordering) -> Option<Slot> {
        self.tree.find(|slot| compare(&self.records[slot]))
    }

    pub(crate) fn first(&self) -> Option<&T> {
        Some(&self.records[self.tree.first()?])
    }

    /// Skip a sorted prefix in logarithmic time even if the original
    /// cursor has left. Inspecting one candidate need not visit its successor.
    pub(crate) fn following(&self, mut skip: impl FnMut(&T) -> bool) -> Option<Slot> {
        self.tree.lower_bound(|slot| {
            if skip(&self.records[slot]) {
                Ordering::Greater
            } else {
                Ordering::Less
            }
        })
    }

    pub(crate) fn successor(&self, slot: Slot) -> Option<Slot> {
        self.tree.successor(slot)
    }

    #[cfg(test)]
    pub(crate) fn tree(&self) -> &Tree {
        &self.tree
    }
}
