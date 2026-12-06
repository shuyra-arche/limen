//! Exact bilateral occupancy, original departure and its software settlement.

use crate::{
    basis::unit::UnitId,
    metal::{
        identity::treaty::Slot,
        processor::treaty::{LeaveReceipt, ProcessorId},
    },
};

use super::{
    Class, DispatchCandidate, Error, Gate, LeaveDestination, LeaveRequest, Occupancy, OccupancyId,
    Placement, RoomState, ready::Ready, wait::Park,
};

impl RoomState {
    pub(crate) fn occupy_candidate(
        &mut self,
        candidate: DispatchCandidate,
        will_resume: bool,
    ) -> Result<Occupancy, Error> {
        self.occupy_nomination(candidate, Class::Ordinary, will_resume)
    }

    pub(super) fn occupy_nomination(
        &mut self,
        candidate: DispatchCandidate,
        class: Class,
        will_resume: bool,
    ) -> Result<Occupancy, Error> {
        if self.nominate_for(candidate.processor(), class)? != Some(candidate) {
            return Err(Error::Busy);
        }
        self.commit_occupancy(candidate.slot, candidate.occupancy, will_resume)
    }

    pub(crate) fn occupy_recoverable(
        &mut self,
        processor: ProcessorId,
        unit: UnitId,
    ) -> Result<Occupancy, Error> {
        let candidate = self.nominate(processor)?.ok_or(Error::State)?;
        if candidate.unit() != unit {
            return Err(Error::State);
        }
        self.commit_occupancy(candidate.slot, candidate.occupancy, true)
    }

    fn commit_occupancy(
        &mut self,
        slot: Slot,
        occupancy: Occupancy,
        will_resume: bool,
    ) -> Result<Occupancy, Error> {
        if will_resume && occupancy.id.0.checked_add(1).is_none() {
            return Err(Error::IdentityExhausted);
        }
        self.unlink_ready(slot);
        self.admissions.get_mut(slot).placement = Placement::Occupied {
            occupancy,
            leave: None,
        };
        self.participants
            .original_mut(occupancy.participation)?
            .occupied = Some(slot);
        Ok(occupancy)
    }

    pub(crate) fn check_occupied(&self, occupancy: Occupancy) -> Result<(), Error> {
        self.active(occupancy).map(|_| ())
    }

    pub(super) fn active(&self, occupancy: Occupancy) -> Result<Slot, Error> {
        let participant = self.participants.original(occupancy.participation)?;
        if participant.processor != occupancy.processor {
            return Err(Error::Gone);
        }
        let slot = participant.occupied.ok_or(Error::Gone)?;
        match self.admissions.get(slot).placement {
            Placement::Occupied {
                occupancy: current, ..
            } if current == occupancy => Ok(slot),
            _ => Err(Error::Gone),
        }
    }

    pub(crate) fn request_leave(
        &mut self,
        occupancy: Occupancy,
        destination: LeaveDestination,
    ) -> Result<(), Error> {
        let slot = self.active(occupancy)?;
        let (class, gate, leave) = match self.admissions.get(slot).placement {
            Placement::Occupied { leave, .. } => (
                self.admissions.get(slot).class(),
                self.admissions.get(slot).gate,
                leave,
            ),
            _ => unreachable!("validated occupancy"),
        };
        if leave.is_some() {
            return Err(Error::Busy);
        }
        if gate == Gate::Shutting && !matches!(destination, LeaveDestination::Release) {
            return Err(Error::Busy);
        }
        let request = match destination {
            LeaveDestination::Ready => LeaveRequest::Ready(OccupancyId(
                occupancy
                    .id
                    .0
                    .checked_add(1)
                    .ok_or(Error::IdentityExhausted)?,
            )),
            LeaveDestination::Wait(registration) => LeaveRequest::Wait {
                park: Park::Deadline(registration),
                next: OccupancyId(
                    occupancy
                        .id
                        .0
                        .checked_add(1)
                        .ok_or(Error::IdentityExhausted)?,
                ),
            },
            LeaveDestination::Observe(wait) => {
                if class != Class::Ordinary {
                    return Err(Error::Unsupported);
                }
                LeaveRequest::Wait {
                    park: Park::Observed(wait),
                    next: OccupancyId(
                        occupancy
                            .id
                            .0
                            .checked_add(1)
                            .ok_or(Error::IdentityExhausted)?,
                    ),
                }
            }
            LeaveDestination::Release => LeaveRequest::Release,
        };
        let admission = self.admissions.get_mut(slot);
        let Placement::Occupied { leave, .. } = &mut admission.placement else {
            unreachable!("validated occupancy");
        };
        if matches!(request, LeaveRequest::Release) {
            admission.gate = Gate::Shutting;
        }
        *leave = Some(request);
        Ok(())
    }

    /// An ordinary departure may never consume an outstanding funded Charge.
    pub(crate) fn check_unfunded(&self, occupancy: Occupancy) -> Result<(), Error> {
        self.check_occupied(occupancy)?;
        let participant = self.participants.original(occupancy.participation)?;
        if participant.class() != Class::Ordinary {
            return Err(Error::Unsupported);
        }
        Ok(())
    }

    /// Commit only after the original class's complete departure contract
    /// has been checked under the same Room protection.
    pub(super) fn commit_leave(&mut self, occupancy: Occupancy) -> Result<(), Error> {
        let slot = self.active(occupancy)?;
        let leave = match self.admissions.get(slot).placement {
            Placement::Occupied { leave, .. } => leave.ok_or(Error::State)?,
            _ => unreachable!("validated occupancy"),
        };
        match leave {
            LeaveRequest::Ready(next) => {
                let admission = self.admissions.get_mut(slot);
                assert_eq!(admission.gate, Gate::Open);
                admission.placement = Placement::Ready(Ready::new(next));
                self.enqueue(slot);
            }
            LeaveRequest::Release => self.release_admission(slot),
            LeaveRequest::Wait { park, next } => {
                self.admissions.get_mut(slot).placement = Placement::Waiting {
                    occupancy,
                    park,
                    next,
                };
            }
        }
        self.participants
            .original_mut(occupancy.participation)?
            .occupied = None;
        Ok(())
    }

    pub(crate) fn vacate(&mut self, receipt: LeaveReceipt<Occupancy>) -> Result<(), Error> {
        self.check_unfunded(receipt.occupancy())?;
        self.commit_leave(receipt.occupancy())
    }
}
