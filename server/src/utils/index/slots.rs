//! Prepaid positions for records whose owner already issues their identity.
//! A physical slot alone is valid only under continuous owner protection.
//! Rediscovery must check the retained identity before changing the record.

use crate::utils::identity::treaty::Slot;
use core::{
    mem,
    ops::{Index, IndexMut},
};

pub(crate) enum Entry<T> {
    Free(Option<Slot>),
    Occupied(T),
}

impl<T> Entry<T> {
    pub(crate) const EMPTY: Self = Self::Free(None);
}

/// The same free chain can be backed by an embedded array or external
/// storage. Embedded queues keep their original last-returned-first order.
enum Storage<T: 'static, const N: usize> {
    Embedded([Entry<T>; N]),
    Supplied(&'static mut [Entry<T>]),
}

pub(crate) struct Slots<T: 'static, const N: usize = 0> {
    storage: Storage<T, N>,
    free: Option<Slot>,
}

impl<T, const N: usize> Slots<T, N> {
    pub(crate) const fn new(entries: &'static mut [Entry<T>]) -> Self {
        let free = Self::link(entries);
        Self {
            storage: Storage::Supplied(entries),
            free,
        }
    }

    pub(crate) const fn embedded() -> Self {
        let mut entries = [const { Entry::EMPTY }; N];
        let free = Self::link(&mut entries);
        Self {
            storage: Storage::Embedded(entries),
            free,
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

    fn entries(&self) -> &[Entry<T>] {
        match &self.storage {
            Storage::Embedded(entries) => entries,
            Storage::Supplied(entries) => entries,
        }
    }

    fn entries_mut(&mut self) -> &mut [Entry<T>] {
        match &mut self.storage {
            Storage::Embedded(entries) => entries,
            Storage::Supplied(entries) => entries,
        }
    }

    pub(crate) fn capacity(&self) -> usize {
        self.entries().len()
    }

    /// Only after the owner of a weak index has retired. Linear material
    /// cannot be discarded through this operation.
    pub(crate) fn clear(&mut self)
    where
        T: Copy,
    {
        let mut free = None;
        for (i, entry) in self.entries_mut().iter_mut().enumerate().rev() {
            *entry = Entry::Free(free);
            free = Slot::new(i);
        }
        self.free = free;
    }

    pub(crate) fn vacant(&self) -> Option<Slot> {
        self.free
    }

    pub(crate) fn at(&self, slot: Slot) -> Option<&T> {
        match self.entries().get(slot.index())? {
            Entry::Occupied(value) => Some(value),
            Entry::Free(_) => None,
        }
    }

    pub(crate) fn at_mut(&mut self, slot: Slot) -> Option<&mut T> {
        match self.entries_mut().get_mut(slot.index())? {
            Entry::Occupied(value) => Some(value),
            Entry::Free(_) => None,
        }
    }

    pub(crate) fn insert(&mut self, slot: Slot, value: T) {
        assert_eq!(self.free, Some(slot));
        let entry = &mut self.entries_mut()[slot.index()];
        let Entry::Free(next) = *entry else {
            unreachable!("preflighted free position");
        };
        *entry = Entry::Occupied(value);
        self.free = next;
    }

    pub(crate) fn remove(&mut self, slot: Slot) -> T {
        let free = self.free;
        let entry = &mut self.entries_mut()[slot.index()];
        let Entry::Occupied(value) = mem::replace(entry, Entry::Free(free)) else {
            unreachable!("original occupied position");
        };
        self.free = Some(slot);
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
