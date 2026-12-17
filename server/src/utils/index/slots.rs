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

pub(crate) struct Slots<T: 'static> {
    entries: &'static mut [Entry<T>],
    free: Option<Slot>,
}

impl<T> Slots<T> {
    pub(crate) fn new(entries: &'static mut [Entry<T>]) -> Self {
        let mut free = None;
        for (index, entry) in entries.iter_mut().enumerate().rev() {
            assert!(matches!(entry, Entry::Free(_)));
            *entry = Entry::Free(free);
            free = Some(Slot::new(index).expect("admitted slot capacity"));
        }
        Self { entries, free }
    }

    pub(crate) fn vacant(&self) -> Option<Slot> {
        self.free
    }

    pub(crate) fn at(&self, slot: Slot) -> Option<&T> {
        match self.entries.get(slot.index())? {
            Entry::Occupied(value) => Some(value),
            Entry::Free(_) => None,
        }
    }

    pub(crate) fn at_mut(&mut self, slot: Slot) -> Option<&mut T> {
        match self.entries.get_mut(slot.index())? {
            Entry::Occupied(value) => Some(value),
            Entry::Free(_) => None,
        }
    }

    pub(crate) fn insert(&mut self, slot: Slot, value: T) {
        assert_eq!(self.free, Some(slot));
        let entry = &mut self.entries[slot.index()];
        let Entry::Free(next) = *entry else {
            unreachable!("preflighted free position");
        };
        self.free = next;
        *entry = Entry::Occupied(value);
    }

    pub(crate) fn remove(&mut self, slot: Slot) -> T {
        let entry = &mut self.entries[slot.index()];
        let Entry::Occupied(value) = mem::replace(entry, Entry::Free(self.free)) else {
            unreachable!("original occupied position");
        };
        self.free = Some(slot);
        value
    }
}

impl<T> Index<Slot> for Slots<T> {
    type Output = T;

    fn index(&self, slot: Slot) -> &T {
        self.at(slot).expect("indexed member")
    }
}

impl<T> IndexMut<Slot> for Slots<T> {
    fn index_mut(&mut self, slot: Slot) -> &mut T {
        self.at_mut(slot).expect("indexed member")
    }
}
