//! An original Park stays on its occupancy until the actual machine leave.

use super::{AdmissionId, Error, LeaveRequest, Occupancy, Placement, RoomState};
use crate::basis::{
    sign::{ObservationId, TockId, UnitWaitId},
    unit::{Queue, UnitId},
};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Park {
    Deadline(TockId),
    Observed(ObservationId),
    Unit(UnitWaitId),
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
        let entry = self.units[slot].as_ref().expect("occupied Unit");
        if entry.queue != Queue::Ordinary {
            return Err(Error::Unsupported);
        }
        if entry.withdrawing || !matches!(entry.placement, Placement::Occupied { leave: None, .. })
        {
            return Err(Error::Busy);
        }
        Ok(())
    }

    pub(crate) fn pure_wait(&self, unit: UnitId) -> Result<(Occupancy, TockId), Error> {
        let entry = self
            .units
            .iter()
            .flatten()
            .find(|entry| entry.unit == unit)
            .ok_or(Error::Gone)?;
        match entry.placement.park() {
            Some((occupancy, Park::Deadline(tock))) => Ok((occupancy, tock)),
            _ => Err(Error::State),
        }
    }

    /// The stop owner has cancelled the exact deadline in this Turn. A
    /// pre-Vacate wait still owes its original machine leave.
    pub(crate) fn release_pure_wait(&mut self, occupancy: Occupancy, tock: TockId) {
        let slot = self
            .admission_slot(occupancy.unit(), occupancy.admission())
            .expect("original parked Unit");
        let entry = self.units[slot].as_mut().expect("original admission");
        assert!(entry.placement.park() == Some((occupancy, Park::Deadline(tock))));
        match &mut entry.placement {
            Placement::Occupied { leave, .. } => *leave = Some(LeaveRequest::Release),
            Placement::Waiting { .. } => self.units[slot] = None,
            _ => unreachable!("original parked Unit"),
        }
    }

    /// Find the original registration both before and after its native Vacate.
    pub(crate) fn observation_wait(
        &self,
        unit: UnitId,
        admission: AdmissionId,
    ) -> Result<(Occupancy, ObservationId), Error> {
        let slot = self.admission_slot(unit, admission)?;
        let entry = self.units[slot].as_ref().expect("original admission");
        match entry.placement.park() {
            Some((occupancy, Park::Observed(wait))) => Ok((occupancy, wait)),
            _ => Err(Error::State),
        }
    }

    /// The trusted withdrawal path jointly resolves the exact Tock and closes
    /// this admission. Only settlement with the machine leave can remove it.
    pub(crate) fn withdraw_observation(
        &mut self,
        original: Occupancy,
        wait: ObservationId,
    ) -> Result<(), Error> {
        let slot = self.admission_slot(original.unit, original.admission)?;
        let entry = self.units[slot].as_mut().expect("original admission");
        if entry.placement.park() != Some((original, Park::Observed(wait))) {
            return Err(Error::Gone);
        }
        entry.withdrawing = true;
        Ok(())
    }

    pub(crate) fn settle_observation(
        &mut self,
        occupancy: Occupancy,
        wait: ObservationId,
    ) -> Result<(), Error> {
        self.settle_wait(occupancy, Park::Observed(wait))
    }

    pub(crate) fn withdraw_unit_wait(
        &mut self,
        original: Occupancy,
        wait: UnitWaitId,
    ) -> Result<(), Error> {
        let slot = self.admission_slot(original.unit, original.admission)?;
        let entry = self.units[slot].as_mut().expect("original admission");
        if entry.placement.park() != Some((original, Park::Unit(wait))) {
            return Err(Error::Gone);
        }
        entry.withdrawing = true;
        Ok(())
    }

    pub(crate) fn settle_unit_wait(
        &mut self,
        occupancy: Occupancy,
        wait: UnitWaitId,
    ) -> Result<(), Error> {
        self.settle_wait(occupancy, Park::Unit(wait))
    }

    pub(crate) fn settle_timeout(
        &mut self,
        occupancy: Occupancy,
        tock: TockId,
    ) -> Result<(), Error> {
        self.settle_wait(occupancy, Park::Deadline(tock))
    }

    fn settle_wait(&mut self, occupancy: Occupancy, park: Park) -> Result<(), Error> {
        let slot = self.admission_slot(occupancy.unit, occupancy.admission)?;
        let entry = self.units[slot].as_mut().expect("indexed admission");
        if entry.placement.park() != Some((occupancy, park)) {
            return Err(Error::Gone);
        }
        let Placement::Waiting { next, .. } = entry.placement else {
            // Only Vacate can move the matching Park off its original processor.
            return Err(Error::Busy);
        };
        if entry.withdrawing {
            self.units[slot] = None;
        } else {
            entry.placement = Placement::Ready(next);
            self.enqueue(slot);
        }
        Ok(())
    }

    #[cfg(all(limen_target, target_arch = "riscv64"))]
    pub(crate) fn ready_after(&self, original: Occupancy) -> bool {
        self.units.iter().flatten().any(|entry| {
            entry.unit == original.unit
                && entry.admission == original.admission
                && matches!(entry.placement, Placement::Ready(next) if Some(next.0) == original.id.0.checked_add(1))
        })
    }

    /// A previously woken fault lost its eligibility before the next entry.
    /// Its same prepaid admission can return to Waiting with a fresh Tock.
    #[cfg(all(limen_target, target_arch = "riscv64"))]
    pub(crate) fn rearm_after(&mut self, original: Occupancy, tock: TockId) -> Result<(), Error> {
        let index = self.ready[..self.ready_len].iter().position(|&slot| {
            self.units[slot].as_ref().is_some_and(|entry| entry.unit == original.unit
                && entry.admission == original.admission
                && matches!(entry.placement, Placement::Ready(next) if Some(next.0) == original.id.0.checked_add(1)))
        }).ok_or(Error::Gone)?;
        let entry = self.units[self.ready[index]]
            .as_mut()
            .expect("ready admission");
        let Placement::Ready(next) = entry.placement else {
            unreachable!("matched Ready");
        };
        entry.placement = Placement::Waiting {
            occupancy: original,
            park: Park::Deadline(tock),
            next,
        };
        self.ready.copy_within(index + 1..self.ready_len, index);
        self.ready_len -= 1;
        Ok(())
    }
}
