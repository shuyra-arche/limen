//! The exact admission identity index and its bounded resident slots.
use super::{Admission, ready::ReadyIndex};
use crate::basis::{
    room::{AdmissionId, Error, RoomState},
    unit::UnitId,
};
use crate::utils::{
    identity::treaty::Slot,
    index::{
        Insertion, Tree,
        slots::{OrderedSupply, Slots},
    },
};
use core::{
    num::NonZeroU64,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
};

/// Stable, caller-supplied storage for admissions and their ordered identity index.
pub struct Admissions<const CAPACITY: usize> {
    positions: OrderedSupply<Admission, CAPACITY>,
    ready_revision: AtomicU64,
}

impl<const CAPACITY: usize> Admissions<CAPACITY> {
    pub const fn new() -> Self {
        Self {
            positions: OrderedSupply::new(),
            ready_revision: AtomicU64::new(0),
        }
    }

    pub(crate) fn accepts(&self) -> bool {
        CAPACITY != 0
            && CAPACITY.checked_sub(1).and_then(Slot::new).is_some()
            && self.positions.unoccupied(|next| next.is_none())
            && self.ready_revision.load(Relaxed) == 0
    }

    pub(in crate::basis::room) fn establish(&'static mut self) -> (AdmissionStore, ReadyIndex) {
        let (entries, tree) = self.positions.indexed();
        (
            AdmissionStore {
                entries,
                tree,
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
    entries: Slots<Admission>,
    tree: Tree,
    next: Option<AdmissionId>,
}

impl AdmissionStore {
    /// A candidate slot may have been released or reused. Its caller still
    /// checks the complete original identity before using the observation.
    pub(in crate::basis::room) fn at(&self, slot: Slot) -> Option<&Admission> {
        self.entries.at(slot)
    }

    pub(in crate::basis::room) fn get(&self, slot: Slot) -> &Admission {
        &self.entries[slot]
    }

    pub(in crate::basis::room) fn get_mut(&mut self, slot: Slot) -> &mut Admission {
        &mut self.entries[slot]
    }

    pub(super) fn prepare(&self, unit: UnitId) -> Result<Insertion, Error> {
        self.tree
            .prepare(|other| unit.index_key().cmp(&self.get(other).unit.index_key()))
            .map_err(|_| Error::Busy)
    }

    /// Observe the next free slot and ordinal without consuming either.
    pub(super) fn available(&self) -> Result<(Slot, AdmissionId), Error> {
        let slot = self.entries.vacant().ok_or(Error::Capacity)?;
        let id = self.next.ok_or(Error::IdentityExhausted)?;
        Ok((slot, id))
    }

    /// Consume the position, slot and ordinal from this uninterrupted Turn.
    pub(super) fn insert(&mut self, slot: Slot, position: Insertion, entry: Admission) {
        self.next = entry.admission.0.checked_add(1).map(AdmissionId);
        self.entries.insert(slot, entry);
        self.tree.insert(slot, position);
    }

    pub(super) fn remove(&mut self, slot: Slot) {
        self.tree.remove(slot);
        self.entries.remove(slot);
    }
}

impl RoomState {
    pub(crate) fn boot_admissions(&self) -> usize {
        self.admissions.entries.len()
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
