//! Unit admission identity, eligibility and actual placement.

mod index;
pub(in crate::basis::room) mod park;
mod placement;
pub(super) use index::AdmissionStore;
pub use index::Admissions;
pub(in crate::basis::room) mod ready;

pub(crate) use placement::LeaveDestination;
pub(super) use placement::{LeaveRequest, Placement};

use super::{
    AdmissionId, Class, Error, FundId, FundedStack, Gate, Occupancy, OccupancyId, Room, RoomState,
};
use {
    crate::{basis::unit::UnitId, utils::identity::treaty::Slot},
    metal::processor::treaty::ProcessorId,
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
    pub(super) started: bool,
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

impl RoomState {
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
    pub(super) fn admission_slot(
        &self,
        unit: UnitId,
        admission: AdmissionId,
    ) -> Result<Slot, Error> {
        let slot = self.unit_slot(unit).ok_or(Error::Gone)?;
        (self.admissions.get(slot).admission == admission)
            .then_some(slot)
            .ok_or(Error::Gone)
    }

    fn ready_id(&self, slot: Slot) -> Result<OccupancyId, Error> {
        match self.admissions.get(slot).placement {
            Placement::Ready(ready) => Ok(ready.id),
            _ => Err(Error::Busy),
        }
    }

    /// An exact Ready proves the original machine has no active write to its
    /// continuation. Report whether this admission already committed entry.
    pub(crate) fn ready_started(
        &self,
        unit: UnitId,
        admission: AdmissionId,
    ) -> Result<bool, Error> {
        let slot = self.admission_slot(unit, admission)?;
        self.ready_id(slot)?;
        Ok(self.admissions.get(slot).started)
    }

    #[cfg(limen_target)]
    pub(crate) fn check_first_admission(
        &self,
        kernel: (UnitId, AdmissionId),
        user: UnitId,
    ) -> Result<(), Error> {
        if self.boot_admissions() != 1
            || self.ready_started(kernel.0, kernel.1)?
            || self.unit_slot(user).is_some()
        {
            return Err(Error::State);
        }
        Ok(())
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
        self.ready_id(slot)?;
        if self.admissions.get(slot).started {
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
            Placement::Ready(_) if stoppable || !self.admissions.get(slot).started => {
                self.release_ready(slot);
                Ok(())
            }
            Placement::Occupied { leave: None, .. } if stoppable => {
                self.admissions.get_mut(slot).gate = Gate::Closed;
                Ok(())
            }
            Placement::Occupied {
                leave: Some(LeaveRequest::End),
                ..
            } if stoppable => {
                // Stop can select the Unit's cause, but not dispose of its
                // ExitIntent or the original native departure.
                self.admissions.get_mut(slot).gate = Gate::Closed;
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
                admission.gate = Gate::Closed;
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
    /// Release this exact admission before its first committed entry. A suspended
    /// continuation still needs its original return or settlement path.
    pub fn withdraw_unstarted(&self, unit: UnitId, admission: AdmissionId) -> Result<(), Error> {
        self.check_scope(unit.scope())?;
        self.state
            .acquire(|room| room.withdraw_unstarted(unit, admission))
            .map_err(Error::Acquire)?
    }
}
