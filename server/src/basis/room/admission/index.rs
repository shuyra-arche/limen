//! The exact admission identity index and its bounded resident slots.
use super::{Admission, ready::ReadyIndex};
use crate::basis::{
    room::{AdmissionId, Error, RoomState},
    unit::UnitId,
};
use crate::utils::{
    identity::treaty::Slot,
    index::{Insertion, Link, Tree},
};
use core::{
    num::NonZeroU64,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
};

/// A slot is either available on the free chain or belongs to one exact
/// admission. Its Tree links are stored separately and never move.
enum AdmissionEntry {
    Free { next: Option<Slot> },
    Active(Admission),
}

impl AdmissionEntry {
    const EMPTY: Self = Self::Free { next: None };
}

/// Stable, caller-supplied storage for admissions and their ordered identity index.
pub struct Admissions<const CAPACITY: usize> {
    entries: [AdmissionEntry; CAPACITY],
    links: [Link; CAPACITY],
    ready_revision: AtomicU64,
}

impl<const CAPACITY: usize> Admissions<CAPACITY> {
    pub const fn new() -> Self {
        Self {
            entries: [const { AdmissionEntry::EMPTY }; CAPACITY],
            links: [Link::EMPTY; CAPACITY],
            ready_revision: AtomicU64::new(0),
        }
    }

    pub(crate) fn accepts(&self) -> bool {
        CAPACITY != 0
            && CAPACITY.checked_sub(1).and_then(Slot::new).is_some()
            && self
                .entries
                .iter()
                .all(|entry| matches!(entry, AdmissionEntry::Free { next: None }))
            && self.links.iter().all(|link| *link == Link::EMPTY)
            && self.ready_revision.load(Relaxed) == 0
    }

    pub(in crate::basis::room) fn establish(&'static mut self) -> (AdmissionStore, ReadyIndex) {
        let mut free = None;
        for (index, entry) in self.entries.iter_mut().enumerate().rev() {
            let slot = Slot::new(index).expect("admission capacity checked");
            *entry = AdmissionEntry::Free { next: free };
            free = Some(slot);
        }
        let tree = Tree::new(&mut self.links);
        (
            AdmissionStore {
                entries: &mut self.entries,
                tree,
                free,
                next: Some(AdmissionId(NonZeroU64::MIN)),
            },
            ReadyIndex::new(&self.ready_revision),
        )
    }
}

impl<const CAPACITY: usize> Default for Admissions<CAPACITY> {
    fn default() -> Self {
        Self::new()
    }
}

pub(in crate::basis::room) struct AdmissionStore {
    entries: &'static mut [AdmissionEntry],
    tree: Tree,
    free: Option<Slot>,
    next: Option<AdmissionId>,
}

impl AdmissionStore {
    /// A candidate slot may have been released or reused. Its caller still
    /// checks the complete original identity before using the observation.
    pub(in crate::basis::room) fn at(&self, slot: Slot) -> Option<&Admission> {
        match self.entries.get(slot.index())? {
            AdmissionEntry::Active(admission) => Some(admission),
            AdmissionEntry::Free { .. } => None,
        }
    }

    pub(in crate::basis::room) fn get(&self, slot: Slot) -> &Admission {
        self.at(slot).expect("indexed admission slot is active")
    }

    pub(in crate::basis::room) fn get_mut(&mut self, slot: Slot) -> &mut Admission {
        match &mut self.entries[slot.index()] {
            AdmissionEntry::Active(admission) => admission,
            AdmissionEntry::Free { .. } => unreachable!("indexed admission slot is free"),
        }
    }

    pub(super) fn prepare(&self, unit: UnitId) -> Result<Insertion, Error> {
        self.tree
            .prepare(|other| unit.index_key().cmp(&self.get(other).unit.index_key()))
            .map_err(|_| Error::Busy)
    }

    /// Observe the next free slot and ordinal without consuming either.
    pub(super) fn available(&self) -> Result<(Slot, AdmissionId), Error> {
        let slot = self.free.ok_or(Error::Capacity)?;
        let id = self.next.ok_or(Error::IdentityExhausted)?;
        Ok((slot, id))
    }

    /// Consume the position, slot and ordinal from this uninterrupted Turn.
    pub(super) fn insert(&mut self, slot: Slot, position: Insertion, entry: Admission) {
        let AdmissionEntry::Free { next } = self.entries[slot.index()] else {
            unreachable!("free chain points to an active admission")
        };
        self.free = next;
        self.next = entry.admission.0.checked_add(1).map(AdmissionId);
        self.entries[slot.index()] = AdmissionEntry::Active(entry);
        self.tree.insert(slot, position);
    }

    pub(super) fn remove(&mut self, slot: Slot) {
        self.tree.remove(slot);
        self.entries[slot.index()] = AdmissionEntry::Free { next: self.free };
        self.free = Some(slot);
    }
}

impl RoomState {
    pub(crate) fn boot_admissions(&self) -> usize {
        self.admissions.tree.len()
    }

    pub(in crate::basis::room) fn unit_slot(&self, unit: UnitId) -> Option<Slot> {
        if unit.scope() != self.scope {
            return None;
        }
        self.admissions.tree.find(|other| {
            unit.index_key()
                .cmp(&self.admissions.get(other).unit.index_key())
        })
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/room/admission.rs"]
mod tests;

native_fixture! {
    #[path = "../../../../tests/basis/room/description.rs"]
    mod description;
}
