//! Unit admission identity, eligibility and actual placement.

mod placement;

pub(crate) use placement::LeaveDestination;
pub(super) use placement::{LeaveRequest, Placement};

use super::{
    AdmissionId, Class, Error, FundId, FundedStack, Gate, Occupancy, OccupancyId, Room, RoomState,
    ready::{Ready, ReadyIndex},
};
use crate::{
    basis::unit::UnitId,
    metal::{
        identity::treaty::Slot,
        index::{Link, Tree},
        processor::treaty::ProcessorId,
    },
};
use core::{
    num::NonZeroU64,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
};

#[derive(Clone, Copy)]
pub(crate) enum Processors {
    Any,
    Qualified(ProcessorId, Option<ProcessorId>),
}

impl Processors {
    pub(super) fn permits(self, processor: ProcessorId) -> bool {
        match self {
            Self::Any => true,
            Self::Qualified(original, peer) => processor == original || peer == Some(processor),
        }
    }
}

/// Actual membership of a Unit in its selected dispatch class. Only a funded
/// admission can retain the history of a charged departure.
#[derive(Clone, Copy)]
enum AdmissionClass {
    Ordinary,
    Funded { id: FundId, stack: FundedStack },
}

impl AdmissionClass {
    fn new(class: Class) -> Self {
        match class {
            Class::Ordinary => Self::Ordinary,
            Class::Funded(id) => Self::Funded {
                id,
                stack: FundedStack::Unentered,
            },
        }
    }
}

pub(super) struct Admission {
    pub(super) unit: UnitId,
    pub(super) admission: AdmissionId,
    pub(super) processors: Processors,
    class: AdmissionClass,
    pub(super) placement: Placement,
    pub(super) gate: Gate,
}

impl Admission {
    pub(super) fn class(&self) -> Class {
        match self.class {
            AdmissionClass::Ordinary => Class::Ordinary,
            AdmissionClass::Funded { id, .. } => Class::Funded(id),
        }
    }

    pub(super) fn funded_stack(&self, fund: FundId) -> Result<FundedStack, Error> {
        match self.class {
            AdmissionClass::Funded { id, stack } if id == fund => Ok(stack),
            _ => Err(Error::Gone),
        }
    }

    pub(super) fn set_funded_stack(&mut self, fund: FundId, stack: FundedStack) {
        match &mut self.class {
            AdmissionClass::Funded {
                id,
                stack: original,
            } if *id == fund => *original = stack,
            _ => unreachable!("original funded admission"),
        }
    }
}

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

    pub(super) fn establish(&'static mut self) -> (AdmissionStore, ReadyIndex) {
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

pub(super) struct AdmissionStore {
    entries: &'static mut [AdmissionEntry],
    tree: Tree,
    free: Option<Slot>,
    next: Option<AdmissionId>,
}

impl AdmissionStore {
    /// A candidate slot may have been released or reused. Its caller still
    /// checks the complete original identity before using the observation.
    pub(super) fn at(&self, slot: Slot) -> Option<&Admission> {
        match self.entries.get(slot.index())? {
            AdmissionEntry::Active(admission) => Some(admission),
            AdmissionEntry::Free { .. } => None,
        }
    }

    pub(super) fn get(&self, slot: Slot) -> &Admission {
        self.at(slot).expect("indexed admission slot is active")
    }

    pub(super) fn get_mut(&mut self, slot: Slot) -> &mut Admission {
        match &mut self.entries[slot.index()] {
            AdmissionEntry::Active(admission) => admission,
            AdmissionEntry::Free { .. } => unreachable!("indexed admission slot is free"),
        }
    }
}

impl RoomState {
    pub(crate) fn submit(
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
            gate: Gate::Open,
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
    pub(crate) fn cancel_ready(&mut self, unit: UnitId) -> Result<(), Error> {
        let slot = self.unit_slot(unit).ok_or(Error::Busy)?;
        self.ready_id(slot)?;
        self.release_ready(slot);
        Ok(())
    }

    pub(super) fn release_ready(&mut self, slot: Slot) {
        self.unlink_ready(slot);
        self.release_admission(slot);
    }

    /// Remove an already settled admission and its exact Fund membership.
    /// The caller has removed any Ready link and settled the original use.
    pub(super) fn release_admission(&mut self, slot: Slot) {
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

    pub(super) fn unit_slot(&self, unit: UnitId) -> Option<Slot> {
        if unit.scope() != self.scope {
            return None;
        }
        self.admissions.tree.find(|other| {
            unit.index_key()
                .cmp(&self.admissions.get(other).unit.index_key())
        })
    }

    pub(super) fn admission_slot(
        &self,
        unit: UnitId,
        admission: AdmissionId,
    ) -> Result<Slot, Error> {
        let slot = match self.unit_slot(unit) {
            Some(slot) => slot,
            None => {
                #[cfg(limen_target)]
                if let Some(mut out) = crate::metal::platform::boot::treaty::console() {
                    use core::fmt::Write;
                    let _ = writeln!(out, "TRACE D: lookup missing {unit:?} {admission:?}");
                }
                return Err(Error::Gone);
            }
        };
        let actual = self.admissions.get(slot).admission;
        #[cfg(limen_target)]
        if actual != admission {
            if let Some(mut out) = crate::metal::platform::boot::treaty::console() {
                use core::fmt::Write;
                let _ = writeln!(out, "TRACE D: admission expected {admission:?} found {actual:?}");
            }
        }
        (actual == admission).then_some(slot).ok_or(Error::Gone)
    }

    fn ready_id(&self, slot: Slot) -> Result<OccupancyId, Error> {
        match self.admissions.get(slot).placement {
            Placement::Ready(ready) => Ok(ready.id),
            _ => Err(Error::Busy),
        }
    }

    /// An exact Ready proves the original machine has no active write to its
    /// continuation. Report whether this admission already reached Occupy.
    pub(crate) fn ready_started(
        &self,
        unit: UnitId,
        admission: AdmissionId,
    ) -> Result<bool, Error> {
        let slot = self.admission_slot(unit, admission)?;
        Ok(self.ready_id(slot)?.0 != NonZeroU64::MIN)
    }

    /// A saved native frame can qualify Stop only while the exact next Ready
    /// still follows the dispatch which captured it.
    pub(crate) fn check_ready_after(&self, original: Occupancy) -> Result<Slot, Error> {
        let slot = self.admission_slot(original.unit, original.admission)?;
        if original.id.0.checked_add(1) != Some(self.ready_id(slot)?.0) {
            return Err(Error::Gone);
        }
        Ok(slot)
    }

    pub(super) fn withdraw_unstarted(
        &mut self,
        unit: UnitId,
        admission: AdmissionId,
    ) -> Result<(), Error> {
        let slot = self.admission_slot(unit, admission)?;
        if self.ready_id(slot)?.0 != NonZeroU64::MIN {
            return Err(Error::Busy);
        }
        self.release_ready(slot);
        Ok(())
    }

    /// Close the execution path for an external Stop. A certified cooperative
    /// entry with an existing dispatch retains that occupancy through its real
    /// native return. Registered waits need their specific settlement owner.
    pub(crate) fn begin_stop(&mut self, unit: UnitId, stoppable: bool) -> Result<(), Error> {
        let Some(slot) = self.unit_slot(unit) else {
            return Ok(());
        };
        match self.admissions.get(slot).placement {
            Placement::Ready(ready) if stoppable || ready.id.0 == NonZeroU64::MIN => {
                self.release_ready(slot);
                Ok(())
            }
            Placement::Occupied { leave: None, .. } if stoppable => {
                self.admissions.get_mut(slot).gate = Gate::Shutting;
                Ok(())
            }
            Placement::Occupied {
                leave: Some(LeaveRequest::Ready(_)),
                ..
            } if stoppable => {
                let admission = self.admissions.get_mut(slot);
                let Placement::Occupied {
                    leave: Some(request),
                    ..
                } = &mut admission.placement
                else {
                    unreachable!("original Ready leave");
                };
                *request = LeaveRequest::Release;
                admission.gate = Gate::Shutting;
                Ok(())
            }
            _ => Err(Error::Busy),
        }
    }

    pub(crate) fn admission(&self, unit: UnitId) -> Option<AdmissionId> {
        let slot = self.unit_slot(unit)?;
        Some(self.admissions.get(slot).admission)
    }

    pub(crate) fn admitted(&self, unit: UnitId) -> bool {
        self.admission(unit).is_some()
    }
}

impl Room {
    /// Release this exact admission before its first Occupy. A suspended
    /// continuation still needs its original return or settlement path.
    pub fn withdraw_unstarted(&self, unit: UnitId, admission: AdmissionId) -> Result<(), Error> {
        self.check_scope(unit.scope())?;
        self.state
            .acquire(|room| room.withdraw_unstarted(unit, admission))
            .map_err(Error::Acquire)?
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/room/admission.rs"]
mod tests;
