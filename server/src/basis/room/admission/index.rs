//! The exact admission identity index and its bounded resident slots.
use super::{
    Admission, AdmissionClass, Placement, Processors,
    ready::{Ready, ReadyIndex},
};
use crate::basis::{
    room::{AdmissionId, Class, Error, Gate, OccupancyId, RoomState},
    unit::UnitId,
};
use crate::utils::{
    identity::treaty::Slot,
    index::{Link, Tree},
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
}

impl RoomState {
    #[cfg(limen_target)]
    pub(crate) fn boot_admissions(&self) -> usize {
        self.admissions.tree.len()
    }

    pub(crate) fn admit(
        &mut self,
        input: crate::basis::unit::Submission<'_>,
    ) -> Result<AdmissionId, Error> {
        let (unit, processors, class) = input.placement();
        let admission = self.submit(unit, processors, class)?;
        input.commit(admission);
        Ok(admission)
    }

    pub(in crate::basis::room) fn submit(
        &mut self,
        unit: UnitId,
        processors: Processors,
        class: Class,
    ) -> Result<AdmissionId, Error> {
        if unit.scope() != self.scope {
            return Err(Error::Gone);
        }
        // One ordered traversal rejects duplicates and prepares the insert
        // under this same Turn, before consuming either a slot or ordinal.
        let position = self
            .admissions
            .tree
            .prepare(|other| {
                unit.index_key()
                    .cmp(&self.admissions.get(other).unit.index_key())
            })
            .map_err(|_| Error::Busy)?;
        if let Class::Funded(id) = class {
            if id.room != self.scope {
                return Err(Error::Gone);
            }
            self.check_funded_admission(id)?;
        }

        let slot = self.admissions.free.ok_or(Error::Capacity)?;
        let admission = self.admissions.next.ok_or(Error::IdentityExhausted)?;
        let next = match &self.admissions.entries[slot.index()] {
            AdmissionEntry::Free { next } => *next,
            AdmissionEntry::Active(_) => unreachable!("free chain points to an active admission"),
        };

        // From here onward the operation is deterministic under the Room Turn.
        self.admissions.free = next;
        self.admissions.next = admission.0.checked_add(1).map(AdmissionId);
        self.admissions.entries[slot.index()] = AdmissionEntry::Active(Admission {
            unit,
            admission,
            processors,
            class: AdmissionClass::new(class),
            placement: Placement::Ready(Ready::new(OccupancyId(NonZeroU64::MIN))),
            gate: Gate::Opened,
            started: false,
        });
        self.admissions.tree.insert(slot, position);
        if let Class::Funded(id) = class {
            self.fund_for_mut(id).expect("original Fund").admit();
        }
        self.enqueue(slot);
        Ok(admission)
    }

    /// A Ready placement exists only before first entry or after its original
    /// dispatcher confirmed the departure. An occupied or waiting Unit keeps
    /// its own outstanding leave or wake duty.
    pub(in crate::basis::room) fn release_admission(&mut self, slot: Slot) {
        let class = self.admissions.get(slot).class();
        self.admissions.tree.remove(slot);
        let next = self.admissions.free;
        self.admissions.entries[slot.index()] = AdmissionEntry::Free { next };
        self.admissions.free = Some(slot);
        if let Class::Funded(id) = class {
            self.fund_for_mut(id)
                .expect("original Fund")
                .release_admission();
        }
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
