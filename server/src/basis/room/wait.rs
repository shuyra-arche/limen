//! An original Park stays on its occupancy until the actual machine leave.

use super::{
    AdmissionId, Class, Error, Gate, LeaveRequest, Occupancy, Placement, RoomState, ready::Ready,
};
use crate::basis::{
    sign::{DeadlineId, TockId},
    unit::UnitId,
};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Park {
    Deadline(DeadlineId),
    Observed(TockId),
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

impl RoomState {
    pub(crate) fn check_observation_arm(&self, occupancy: Occupancy) -> Result<(), Error> {
        let slot = self.active(occupancy)?;
        let entry = self.admissions.entries[slot]
            .as_ref()
            .expect("occupied Unit");
        if entry.class() != Class::Ordinary {
            return Err(Error::Unsupported);
        }
        if entry.gate == Gate::Shutting
            || !matches!(entry.placement, Placement::Occupied { leave: None, .. })
        {
            return Err(Error::Busy);
        }
        Ok(())
    }

    pub(crate) fn pure_wait(&self, unit: UnitId) -> Result<(Occupancy, DeadlineId), Error> {
        let slot = self.unit_slot(unit).ok_or(Error::Gone)?;
        let entry = self.admissions.entries[slot]
            .as_ref()
            .expect("original admission");
        match entry.placement.park() {
            Some((occupancy, Park::Deadline(tock))) => Ok((occupancy, tock)),
            _ => Err(Error::State),
        }
    }

    /// The stop owner has cancelled the exact deadline in this Turn. A
    /// pre-Vacate wait still owes its original machine leave.
    pub(crate) fn release_pure_wait(&mut self, occupancy: Occupancy, tock: DeadlineId) {
        let slot = self
            .admission_slot(occupancy.unit(), occupancy.admission())
            .expect("original parked Unit");
        let entry = self.admissions.entries[slot]
            .as_mut()
            .expect("original admission");
        assert!(entry.placement.park() == Some((occupancy, Park::Deadline(tock))));
        entry.gate = Gate::Shutting;
        match &mut entry.placement {
            Placement::Occupied { leave, .. } => *leave = Some(LeaveRequest::Release),
            Placement::Waiting { .. } => self.release_admission(slot),
            _ => unreachable!("original parked Unit"),
        }
    }

    /// Find the original registration both before and after its native Vacate.
    pub(crate) fn observation_wait(
        &self,
        unit: UnitId,
        admission: AdmissionId,
    ) -> Result<(Occupancy, TockId), Error> {
        let slot = self.admission_slot(unit, admission)?;
        let entry = self.admissions.entries[slot]
            .as_ref()
            .expect("original admission");
        match entry.placement.park() {
            Some((occupancy, Park::Observed(wait))) => Ok((occupancy, wait)),
            _ => Err(Error::State),
        }
    }

    /// Only Vacate publishes Waiting for this exact admission and machine leave.
    pub(crate) fn observation_departed(&self, original: Occupancy, wait: TockId) -> bool {
        self.admission_slot(original.unit(), original.admission())
            .ok()
            .and_then(|slot| self.admissions.entries[slot].as_ref())
            .is_some_and(|entry| {
                matches!(entry.placement,
                Placement::Waiting { occupancy, park: Park::Observed(id), .. }
                    if occupancy == original && id == wait)
            })
    }

    /// The trusted withdrawal path jointly resolves the exact Tock and closes
    /// this admission. Only settlement with the machine leave can remove it.
    pub(crate) fn withdraw_observation(
        &mut self,
        original: Occupancy,
        wait: TockId,
    ) -> Result<(), Error> {
        let slot = self.admission_slot(original.unit, original.admission)?;
        let entry = self.admissions.entries[slot]
            .as_mut()
            .expect("original admission");
        if entry.placement.park() != Some((original, Park::Observed(wait))) {
            return Err(Error::Gone);
        }
        entry.gate = Gate::Shutting;
        Ok(())
    }

    pub(crate) fn settle_observation(
        &mut self,
        occupancy: Occupancy,
        wait: TockId,
    ) -> Result<(), Error> {
        self.settle_wait(occupancy, Park::Observed(wait))
    }

    pub(crate) fn settle_timeout(
        &mut self,
        occupancy: Occupancy,
        tock: DeadlineId,
    ) -> Result<(), Error> {
        self.settle_wait(occupancy, Park::Deadline(tock))
    }

    fn settle_wait(&mut self, occupancy: Occupancy, park: Park) -> Result<(), Error> {
        let slot = self.admission_slot(occupancy.unit, occupancy.admission)?;
        let entry = self.admissions.entries[slot]
            .as_mut()
            .expect("indexed admission");
        if entry.placement.park() != Some((occupancy, park)) {
            return Err(Error::Gone);
        }
        let Placement::Waiting { next, .. } = entry.placement else {
            // Only Vacate can move the matching Park off its original processor.
            return Err(Error::Busy);
        };
        if entry.gate == Gate::Shutting {
            self.release_admission(slot);
        } else {
            entry.placement = Placement::Ready(Ready::new(next));
            self.enqueue(slot);
        }
        Ok(())
    }

    pub(crate) fn ready_after(&self, original: Occupancy) -> bool {
        self.ready_successor(original).is_some()
    }

    fn ready_successor(&self, original: Occupancy) -> Option<(usize, super::OccupancyId)> {
        let slot = self
            .admission_slot(original.unit, original.admission)
            .ok()?;
        let entry = self.admissions.entries[slot]
            .as_ref()
            .expect("original admission");
        let Placement::Ready(ready) = entry.placement else {
            return None;
        };
        (Some(ready.id.0) == original.id.0.checked_add(1)).then_some((slot, ready.id))
    }

    /// A previously woken fault lost its eligibility before the next entry.
    /// Its same prepaid admission can return to Waiting with a fresh Tock.
    pub(crate) fn rearm_after(
        &mut self,
        original: Occupancy,
        tock: DeadlineId,
    ) -> Result<(), Error> {
        let (slot, next) = self.ready_successor(original).ok_or(Error::Gone)?;
        self.unlink_ready(slot);
        let admission = self.admissions.entries[slot]
            .as_mut()
            .expect("original Ready");
        admission.placement = Placement::Waiting {
            occupancy: original,
            park: Park::Deadline(tock),
            next,
        };
        Ok(())
    }
}
