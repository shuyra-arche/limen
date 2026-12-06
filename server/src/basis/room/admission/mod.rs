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

/// Stable storage for one Room's admissions and its Ready revision.
pub struct Admissions<const CAPACITY: usize> {
    entries: [Option<Admission>; CAPACITY],
    ready_revision: AtomicU64,
}

impl<const CAPACITY: usize> Admissions<CAPACITY> {
    pub const fn new() -> Self {
        Self {
            entries: [const { None }; CAPACITY],
            ready_revision: AtomicU64::new(0),
        }
    }

    pub(crate) fn accepts(&self) -> bool {
        CAPACITY != 0
            && self.entries.iter().all(Option::is_none)
            && self.ready_revision.load(Relaxed) == 0
    }

    pub(super) fn establish(&'static mut self) -> (AdmissionStore, ReadyIndex) {
        (
            AdmissionStore {
                entries: &mut self.entries,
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
    pub(super) entries: &'static mut [Option<Admission>],
    next: Option<AdmissionId>,
}

impl RoomState {
    pub(crate) fn submit(
        &mut self,
        unit: UnitId,
        processors: Processors,
        class: Class,
    ) -> Result<AdmissionId, Error> {
        if self.admitted(unit) {
            return Err(Error::Busy);
        }
        if let Class::Funded(id) = class {
            if id.room != unit.scope() {
                return Err(Error::Gone);
            }
            self.check_funded_admission(id)?;
        }
        // Ready preserves placement even before a target participates.
        let slot = self
            .admissions
            .entries
            .iter()
            .position(Option::is_none)
            .ok_or(Error::Capacity)?;
        let admission = self.admissions.next.ok_or(Error::IdentityExhausted)?;
        self.admissions.next = admission.0.checked_add(1).map(AdmissionId);
        self.admissions.entries[slot] = Some(Admission {
            unit,
            admission,
            processors,
            class: AdmissionClass::new(class),
            placement: Placement::Ready(Ready::new(OccupancyId(NonZeroU64::MIN))),
            gate: Gate::Open,
        });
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

    fn release_ready(&mut self, slot: usize) {
        self.unlink_ready(slot);
        self.release_admission(slot);
    }

    /// Remove an already settled admission and its exact Fund membership.
    /// The caller has removed any Ready link and settled the original use.
    pub(super) fn release_admission(&mut self, slot: usize) {
        let admission = self.admissions.entries[slot]
            .take()
            .expect("original admission");
        if let Class::Funded(id) = admission.class() {
            self.fund_for_mut(id)
                .expect("original Fund")
                .release_admission();
        }
    }

    pub(super) fn unit_slot(&self, unit: UnitId) -> Option<usize> {
        self.admissions
            .entries
            .iter()
            .position(|slot| slot.as_ref().is_some_and(|entry| entry.unit == unit))
    }

    fn ready_id(&self, slot: usize) -> Result<OccupancyId, Error> {
        match self.admissions.entries[slot]
            .as_ref()
            .expect("original admission")
            .placement
        {
            Placement::Ready(ready) => Ok(ready.id),
            _ => Err(Error::Busy),
        }
    }

    pub(super) fn admission_slot(
        &self,
        unit: UnitId,
        admission: AdmissionId,
    ) -> Result<usize, Error> {
        self.admissions
            .entries
            .iter()
            .position(|slot| {
                slot.as_ref()
                    .is_some_and(|entry| entry.unit == unit && entry.admission == admission)
            })
            .ok_or(Error::Gone)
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
    pub(crate) fn check_ready_after(&self, original: Occupancy) -> Result<usize, Error> {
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
        let entry = self.admissions.entries[slot]
            .as_mut()
            .expect("original admission");
        match &mut entry.placement {
            Placement::Ready(ready) if stoppable || ready.id.0 == NonZeroU64::MIN => {
                self.release_ready(slot);
                Ok(())
            }
            Placement::Occupied { leave: None, .. } if stoppable => {
                entry.gate = Gate::Shutting;
                Ok(())
            }
            Placement::Occupied {
                leave: Some(request @ LeaveRequest::Ready(_)),
                ..
            } if stoppable => {
                *request = LeaveRequest::Release;
                entry.gate = Gate::Shutting;
                Ok(())
            }
            _ => Err(Error::Busy),
        }
    }

    pub(crate) fn admission(&self, unit: UnitId) -> Option<AdmissionId> {
        let slot = self.unit_slot(unit)?;
        Some(
            self.admissions.entries[slot]
                .as_ref()
                .expect("original admission")
                .admission,
        )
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
