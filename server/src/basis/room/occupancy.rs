//! Exact bilateral occupancy, original departure and its software settlement.

use {crate::utils::identity::treaty::Slot, metal::processor::treaty::LeaveReceipt};

use super::{
    Class, DispatchCandidate, Error, Gate, LeaveDestination, LeaveRequest, Occupancy, OccupancyId,
    Placement, RoomState,
    admission::{park::Park, ready::Ready},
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
        let occupancy = self.commit_occupancy(candidate, will_resume)?;
        self.admissions.get_mut(candidate.slot).started = true;
        Ok(occupancy)
    }

    fn commit_occupancy(
        &mut self,
        candidate: DispatchCandidate,
        needs_successor: bool,
    ) -> Result<Occupancy, Error> {
        let DispatchCandidate { slot, occupancy } = candidate;
        if needs_successor && occupancy.id.0.checked_add(1).is_none() {
            return Err(Error::IdentityExhausted);
        }
        // The exact nomination and successor capacity have been checked
        // under this uninterrupted Turn. Neither side can now reject the commit.
        self.unlink_ready(slot);
        self.admissions.get_mut(slot).placement = Placement::Occupied {
            occupancy,
            leave: None,
        };
        self.participants
            .original_mut(occupancy.participation)
            .expect("participant validated by exact nomination")
            .occupied = Some(slot);
        Ok(occupancy)
    }

    /// Reserve the exact Ready without committing a native entry. Its
    /// dispatcher must still own the unique future entry or withdrawal.
    pub(crate) fn prepare_occupancy(
        &mut self,
        candidate: DispatchCandidate,
    ) -> Result<Occupancy, Error> {
        self.check_preparation(candidate)?;
        self.commit_occupancy(candidate, false)
    }

    pub(crate) fn check_preparation(&self, candidate: DispatchCandidate) -> Result<(), Error> {
        if self.nominate(candidate.processor())? != Some(candidate) {
            return Err(Error::Busy);
        }
        // Even a never-entered withdrawal may expose this identity.
        candidate
            .occupancy
            .id
            .0
            .checked_add(1)
            .ok_or(Error::IdentityExhausted)?;
        Ok(())
    }

    /// The dispatcher still owns the exact unentered start opportunity.
    /// Recheck both live Room gates and commit entry under its original Turn.
    pub(crate) fn arm_prepared(&mut self, occupancy: Occupancy) -> Result<(), Error> {
        self.check_unfunded(occupancy)?;
        let slot = self.active(occupancy)?;
        let participant = self.participants.original(occupancy.participation)?;
        let admission = self.admissions.get_mut(slot);
        if participant.gate != Gate::Opened
            || admission.gate != Gate::Opened
            || !matches!(admission.placement, Placement::Occupied { leave: None, .. })
        {
            return Err(Error::Busy);
        }
        admission.started = true;
        Ok(())
    }

    /// Only the dispatcher which excludes all future entry may withdraw.
    /// No native Leave exists. A still-open admission receives a fresh round
    /// without changing whether it ever committed entry.
    pub(crate) fn withdraw_prepared(&mut self, occupancy: Occupancy) -> Result<(), Error> {
        self.check_unfunded(occupancy)?;
        let slot = self.active(occupancy)?;
        let admission = self.admissions.get_mut(slot);
        if !matches!(admission.placement, Placement::Occupied { leave: None, .. }) {
            return Err(Error::Busy);
        }
        if admission.gate == Gate::Closed {
            self.release_admission(slot);
        } else {
            let next = occupancy.id.0.checked_add(1).expect("reserved successor");
            admission.placement = Placement::Ready(Ready::new(OccupancyId(next)));
            self.enqueue(slot);
        }
        self.participants
            .original_mut(occupancy.participation)
            .expect("original prepared participant")
            .occupied = None;
        Ok(())
    }

    pub(crate) fn check_occupied(&self, occupancy: Occupancy) -> Result<(), Error> {
        self.active(occupancy).map(|_| ())
    }

    /// Allow another native step only on the same still-open dispatch.
    pub(crate) fn check_continuing(&self, occupancy: Occupancy) -> Result<(), Error> {
        let entry = self.admissions.get(self.active(occupancy)?);
        let participant = self.participants.original(occupancy.participation)?;
        if !entry.started
            || participant.gate != Gate::Opened
            || entry.gate != Gate::Opened
            || !matches!(entry.placement, Placement::Occupied { leave: None, .. })
        {
            return Err(Error::Busy);
        }
        Ok(())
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
        if gate == Gate::Closed && !matches!(destination, LeaveDestination::Release) {
            return Err(Error::Busy);
        }
        let next = || {
            occupancy
                .id
                .0
                .checked_add(1)
                .map(OccupancyId)
                .ok_or(Error::IdentityExhausted)
        };
        let request = match destination {
            LeaveDestination::Ready => LeaveRequest::Ready(next()?),
            LeaveDestination::Wait(registration) => LeaveRequest::Wait {
                park: Park::Deadline(registration),
                next: next()?,
            },
            LeaveDestination::Observe(wait) => {
                if class != Class::Ordinary {
                    return Err(Error::Unsupported);
                }
                LeaveRequest::Wait {
                    park: Park::Observed(wait),
                    next: next()?,
                }
            }
            LeaveDestination::Release => LeaveRequest::Release,
        };
        let admission = self.admissions.get_mut(slot);
        let Placement::Occupied { leave, .. } = &mut admission.placement else {
            unreachable!("validated occupancy");
        };
        if matches!(request, LeaveRequest::Release) {
            admission.gate = Gate::Closed;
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

    /// Pin the original occupied place to its ExitIntent. The Park uses
    /// this occupancy's identity, needs no successor, and forbids return.
    #[cfg_attr(
        not(any(limen_target, test)),
        expect(dead_code, reason = "the native Exit receiver publishes this Park")
    )]
    pub(crate) fn park_end(&mut self, occupancy: Occupancy) -> Result<(), Error> {
        self.check_unfunded(occupancy)?;
        self.check_continuing(occupancy)?;
        let slot = self.active(occupancy)?;
        let Placement::Occupied { leave, .. } = &mut self.admissions.get_mut(slot).placement else {
            unreachable!("original occupancy");
        };
        *leave = Some(LeaveRequest::End);
        Ok(())
    }

    pub(crate) fn end_parked(&self, occupancy: Occupancy) -> Result<bool, Error> {
        let slot = self.active(occupancy)?;
        Ok(matches!(
            self.admissions.get(slot).placement,
            Placement::Occupied {
                leave: Some(LeaveRequest::End),
                ..
            }
        ))
    }

    /// Called after the exact cooperative Leave and Unit intent handoff
    /// have both been checked under the joint protection.
    pub(crate) fn release_end_park(&mut self, receipt: LeaveReceipt<Occupancy>) {
        let occupancy = receipt.occupancy();
        assert!(receipt.cooperative());
        let slot = self.active(occupancy).expect("original End Park");
        let admission = self.admissions.get_mut(slot);
        let Placement::Occupied {
            leave: Some(request @ LeaveRequest::End),
            ..
        } = &mut admission.placement
        else {
            unreachable!("original End Park");
        };
        *request = LeaveRequest::Release;
        admission.gate = Gate::Closed;
        self.commit_leave(occupancy)
            .expect("original End departure");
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
                assert_eq!(admission.gate, Gate::Opened);
                admission.placement = Placement::Ready(Ready::new(next));
                self.enqueue(slot);
            }
            LeaveRequest::Release => self.release_admission(slot),
            LeaveRequest::End => return Err(Error::Busy),
            LeaveRequest::Wait { park, next } => {
                self.admissions.get_mut(slot).placement = Placement::Waiting {
                    occupancy,
                    park,
                    next,
                };
            }
        }
        self.participants
            .original_mut(occupancy.participation)
            .expect("participant validated by active occupancy")
            .occupied = None;
        Ok(())
    }

    pub(crate) fn vacate(&mut self, receipt: LeaveReceipt<Occupancy>) -> Result<(), Error> {
        self.check_unfunded(receipt.occupancy())?;
        self.commit_leave(receipt.occupancy())
    }
}
