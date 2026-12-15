//! Exact bilateral occupancy, original departure and its software settlement.

use crate::basis::{
    sign::{DeadlineId, TockId},
    unit::LeaveSeal,
};
use {crate::utils::identity::treaty::Slot, metal::processor::treaty::LeaveReceipt};

use super::{
    Class, DispatchCandidate, Error, Gate, LeaveRequest, Occupancy, OccupancyId, Placement,
    RoomState,
    admission::{Admission, Leave, Park, ready::Ready},
    participation::Participant,
};

/// Public within the kernel only for ordinary requests. Call and End
/// require a prepared Unit write and have no standalone constructor.
#[derive(Clone, Copy)]
pub(crate) struct LeaveDestination(Leave<()>);

impl LeaveDestination {
    pub(crate) const READY: Self = Self(Leave::Ready(()));
    pub(crate) const RELEASE: Self = Self(Leave::Release);

    pub(crate) fn wait(id: DeadlineId) -> Self {
        Self(Leave::Wait {
            park: Park::Deadline(id),
            next: (),
        })
    }

    pub(crate) fn observe(id: TockId) -> Self {
        Self(Leave::Wait {
            park: Park::Observed(id),
            next: (),
        })
    }
}

/// Dropping a preparation before acceptance has no effect on either owner.
/// Only Room can inspect the destination or run the captured write.
#[must_use]
pub(crate) struct PreparedLeave<F> {
    original: Occupancy,
    destination: LeaveDestination,
    apply: F,
}

impl<F> PreparedLeave<F> {
    pub(in crate::basis) fn call(_: LeaveSeal, original: Occupancy, apply: F) -> Self {
        let destination = LeaveDestination(Leave::Wait {
            park: Park::Call,
            next: (),
        });
        Self {
            original,
            destination,
            apply,
        }
    }

    pub(in crate::basis) fn exit(_: LeaveSeal, original: Occupancy, apply: F) -> Self {
        Self {
            original,
            destination: LeaveDestination(Leave::End),
            apply,
        }
    }
}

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
        let (slot, participant) = self.active_pair(occupancy)?;
        self.admissions.get(slot).check_continuing(participant)
    }

    pub(super) fn active(&self, occupancy: Occupancy) -> Result<Slot, Error> {
        self.active_pair(occupancy).map(|(slot, _)| slot)
    }

    fn active_pair(&self, occupancy: Occupancy) -> Result<(Slot, &Participant), Error> {
        let participant = self.participants.original(occupancy.participation)?;
        if participant.processor != occupancy.processor {
            return Err(Error::Gone);
        }
        let slot = participant.occupied.ok_or(Error::Gone)?;
        match self.admissions.get(slot).placement {
            Placement::Occupied {
                occupancy: current, ..
            } if current == occupancy => Ok((slot, participant)),
            _ => Err(Error::Gone),
        }
    }

    pub(crate) fn request_leave(
        &mut self,
        original: Occupancy,
        destination: LeaveDestination,
    ) -> Result<(), Error> {
        self.accept_leave(PreparedLeave {
            original,
            destination,
            apply: |_| (),
        })
    }

    /// Cross holds both owners. Resolve every possible refusal before writing
    /// either side. A successful return consumes the Unit action here, while
    /// the original Occupancy is still held until its actual machine return.
    pub(crate) fn accept_leave<R>(
        &mut self,
        input: PreparedLeave<impl FnOnce(Occupancy) -> R>,
    ) -> Result<R, Error> {
        let PreparedLeave {
            original,
            destination: LeaveDestination(target),
            apply,
        } = input;
        let (slot, participant) = self.active_pair(original)?;
        let entry = self.admissions.get(slot);
        match target {
            Leave::Wait {
                park: Park::Call, ..
            }
            | Leave::End => {
                if participant.class() != Class::Ordinary {
                    return Err(Error::Unsupported);
                }
                entry.check_continuing(participant)?;
            }
            _ => {
                if !matches!(entry.placement, Placement::Occupied { leave: None, .. })
                    || (entry.gate == Gate::Closed && !matches!(target, Leave::Release))
                {
                    return Err(Error::Busy);
                }
                if matches!(
                    target,
                    Leave::Wait {
                        park: Park::Observed(_),
                        ..
                    }
                ) && entry.class() != Class::Ordinary
                {
                    return Err(Error::Unsupported);
                }
            }
        }
        let request = match target {
            Leave::Ready(()) => Leave::Ready(original.successor()?),
            Leave::Wait { park, next: () } => Leave::Wait {
                park,
                next: original.successor()?,
            },
            Leave::End => Leave::End,
            Leave::Release => Leave::Release,
        };
        self.install_leave(slot, request);
        Ok(apply(original))
    }

    fn install_leave(&mut self, slot: Slot, request: LeaveRequest) {
        let admission = self.admissions.get_mut(slot);
        let Placement::Occupied { leave, .. } = &mut admission.placement else {
            unreachable!("validated occupancy");
        };
        if matches!(request, LeaveRequest::Release) {
            admission.gate = Gate::Closed;
        }
        *leave = Some(request);
    }

    /// An ordinary departure may never consume an outstanding funded Charge.
    pub(crate) fn check_unfunded(&self, occupancy: Occupancy) -> Result<(), Error> {
        let (_, participant) = self.active_pair(occupancy)?;
        if participant.class() != Class::Ordinary {
            return Err(Error::Unsupported);
        }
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

impl Admission {
    fn check_continuing(&self, participant: &Participant) -> Result<(), Error> {
        if !self.started
            || participant.gate != Gate::Opened
            || self.gate != Gate::Opened
            || !matches!(self.placement, Placement::Occupied { leave: None, .. })
        {
            return Err(Error::Busy);
        }
        Ok(())
    }
}

impl Occupancy {
    fn successor(self) -> Result<OccupancyId, Error> {
        self.id
            .0
            .checked_add(1)
            .map(OccupancyId)
            .ok_or(Error::IdentityExhausted)
    }
}
