//! Unit admission identity, eligibility and actual placement.

mod index;
mod park;
pub(super) mod ready;

pub(super) use index::AdmissionStore;
pub use index::Admissions;
use ready::Ready;

use super::{AdmissionId, Error, FundId, FundedStack, Occupancy, OccupancyId, Room, RoomState};
use crate::basis::{
    sign::{DeadlineId, TockId},
    unit::Submission,
};
use core::num::NonZeroU64;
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

pub(super) struct Admission {
    pub(super) unit: UnitId,
    pub(super) admission: AdmissionId,
    pub(super) processors: Processors,
    // Only a funded admission retains the history of a charged departure.
    funding: Option<(FundId, FundedStack)>,
    pub(super) placement: Placement,
    // Closing this admission does not settle its outstanding placement.
    pub(super) closed: bool,
    pub(super) started: bool,
}

/// Only Ready and Wait need a successor. Preparation carries () until the
/// original occupancy has been checked and Room can issue its next identity.
#[derive(Clone, Copy)]
pub(super) enum Leave<N> {
    Ready(N),
    Wait { park: Park, next: N },
    End,
    Release,
}

pub(super) type LeaveRequest = Leave<OccupancyId>;

/// Requesting a leave does not relinquish an Occupancy. Only Vacate
/// can move a parked Occupancy to Waiting.
#[derive(Clone, Copy)]
pub(super) enum Placement {
    Ready(Ready),
    Occupied {
        occupancy: Occupancy,
        leave: Option<LeaveRequest>,
    },
    Waiting {
        occupancy: Occupancy,
        park: Park,
        next: OccupancyId,
    },
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Park {
    Deadline(DeadlineId),
    Observed(TockId),
    Call,
}

impl Placement {
    fn park(self) -> Option<(Occupancy, Park)> {
        match self {
            Self::Occupied {
                occupancy,
                leave: Some(LeaveRequest::Wait { park, .. }),
            }
            | Self::Waiting {
                occupancy, park, ..
            } => Some((occupancy, park)),
            _ => None,
        }
    }
}

impl Admission {
    pub(super) fn fund_id(&self) -> Option<FundId> {
        self.funding.map(|(id, _)| id)
    }

    pub(super) fn funded_stack(&self, fund: FundId) -> Result<FundedStack, Error> {
        match self.funding {
            Some((id, stack)) if id == fund => Ok(stack),
            _ => Err(Error::Gone),
        }
    }

    pub(super) fn set_funded_stack(&mut self, fund: FundId, stack: FundedStack) {
        match &mut self.funding {
            Some((id, original)) if *id == fund => *original = stack,
            _ => unreachable!("original funded admission"),
        }
    }
}

impl RoomState {
    pub(crate) fn admit(&mut self, input: Submission<'_>) -> Result<AdmissionId, Error> {
        let (unit, processors, fund) = input.placement();
        let admission = self.submit(unit, processors, fund)?;
        input.commit(admission);
        Ok(admission)
    }

    pub(super) fn submit(
        &mut self,
        unit: UnitId,
        processors: Processors,
        fund: Option<FundId>,
    ) -> Result<AdmissionId, Error> {
        if unit.scope() != self.scope {
            return Err(Error::Gone);
        }
        // Duplicate admission precedes Fund and supply errors. Consume the
        // same tree position under this Turn, without a second search.
        let position = self.admissions.prepare(unit)?;
        if let Some(id) = fund {
            if id.room != self.scope {
                return Err(Error::Gone);
            }
            self.check_funded_admission(id)?;
        }

        let (slot, admission) = self.admissions.available()?;

        // The index, Fund membership and Ready link now commit together.
        self.admissions.insert(
            slot,
            position,
            Admission {
                unit,
                admission,
                processors,
                funding: fund.map(|id| (id, FundedStack::Unentered)),
                placement: Placement::Ready(Ready::new(OccupancyId(NonZeroU64::MIN))),
                closed: false,
                started: false,
            },
        );
        if let Some(id) = fund {
            self.participants
                .fund_for_mut(id)
                .expect("original Fund")
                .admit();
        }
        self.enqueue(slot);
        Ok(admission)
    }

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
        let fund = self.admissions.get(slot).fund_id();
        self.admissions.remove(slot);
        if let Some(id) = fund {
            self.participants
                .fund_for_mut(id)
                .expect("original Fund")
                .release_admission();
        }
    }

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
        self.ready_successor(original).map(|(slot, _)| slot)
    }

    fn ready_successor(&self, original: Occupancy) -> Result<(Slot, OccupancyId), Error> {
        let slot = self.admission_slot(original.unit, original.admission)?;
        let next = self.ready_id(slot)?;
        if original.successor() != Ok(next) {
            return Err(Error::Gone);
        }
        Ok((slot, next))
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
                self.admissions.get_mut(slot).closed = true;
                Ok(())
            }
            Placement::Occupied {
                leave: Some(LeaveRequest::End),
                ..
            } if stoppable => {
                // Stop can select the Unit's cause, but not dispose of its
                // ExitIntent or the original native departure.
                self.admissions.get_mut(slot).closed = true;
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
                admission.closed = true;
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
