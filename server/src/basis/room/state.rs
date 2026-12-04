//! Prepaid Room admissions, participation and the original placement transitions.

use core::{
    marker::PhantomData,
    num::NonZeroU64,
    sync::atomic::{
        AtomicU64,
        Ordering::{Acquire, Relaxed, Release},
    },
};

use crate::{
    basis::{
        sign::{DeadlineId, TockId},
        unit::{Queue, UnitId},
    },
    metal::processor::treaty::ProcessorId,
};

use super::{AdmissionId, Error, Occupancy, OccupancyId, ParticipationId, fund::Fund, wait::Park};

#[derive(Clone, Copy)]
pub(crate) enum Processors {
    Any,
    Qualified(ProcessorId, Option<ProcessorId>),
}

impl Processors {
    fn permits(self, processor: ProcessorId) -> bool {
        match self {
            Self::Any => true,
            Self::Qualified(original, peer) => processor == original || peer == Some(processor),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum LeaveDestination {
    Ready,
    Wait(DeadlineId),
    Observe(TockId),
    Release,
}

#[derive(Clone, Copy)]
pub(super) enum LeaveRequest {
    Ready(OccupancyId),
    Wait { park: Park, next: OccupancyId },
    Release,
}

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

#[derive(Clone, Copy)]
pub(super) struct Ready {
    pub(super) id: OccupancyId,
    previous: Option<usize>,
    next: Option<usize>,
}

impl Ready {
    pub(super) fn new(id: OccupancyId) -> Self {
        Self {
            id,
            previous: None,
            next: None,
        }
    }
}

/// A proposal for one dispatch. Preparation may outlive the admission or participation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct DispatchCandidate {
    slot: usize,
    occupancy: Occupancy,
}

impl DispatchCandidate {
    pub(crate) fn unit(self) -> UnitId {
        self.occupancy.unit
    }

    pub(super) fn processor(self) -> ProcessorId {
        self.occupancy.processor
    }

    pub(super) fn participation(self) -> ParticipationId {
        self.occupancy.participation
    }
}

pub(super) struct UnitEntry {
    pub(super) unit: UnitId,
    pub(super) admission: AdmissionId,
    pub(super) processors: Processors,
    pub(super) queue: Queue,
    pub(super) placement: Placement,
    pub(super) funded_stack: super::FundedStack,
    pub(super) withdrawing: bool,
}

pub(super) struct Participant {
    pub(super) round: NonZeroU64,
    // Closing admission does not settle the original occupancy. All four
    // combinations with `occupied` are valid through native departure.
    pub(super) detaching: bool,
    pub(super) processor: ProcessorId,
    pub(super) occupied: Option<usize>,
    pub(super) queue: Queue,
    pub(super) fund: Option<Fund>,
}

impl Participant {
    pub(super) const fn new(processor: ProcessorId, round: NonZeroU64) -> Self {
        Self {
            round,
            detaching: false,
            processor,
            occupied: None,
            queue: Queue::Ordinary,
            fund: None,
        }
    }
}

/// Stable storage for one Room's admissions and its Ready index.
pub struct Admissions<const CAPACITY: usize> {
    units: [Option<UnitEntry>; CAPACITY],
    ready_revision: AtomicU64,
}

impl<const CAPACITY: usize> Admissions<CAPACITY> {
    pub const fn new() -> Self {
        Self {
            units: [const { None }; CAPACITY],
            ready_revision: AtomicU64::new(0),
        }
    }

    pub(crate) fn accepts(&self) -> bool {
        CAPACITY != 0
            && self.units.iter().all(Option::is_none)
            && self.ready_revision.load(Relaxed) == 0
    }
}

impl<const CAPACITY: usize> Default for Admissions<CAPACITY> {
    fn default() -> Self {
        Self::new()
    }
}

/// Stable storage for actual Room participants.
pub struct Participants<const CAPACITY: usize> {
    entries: [Option<Participant>; CAPACITY],
}

impl<const CAPACITY: usize> Participants<CAPACITY> {
    pub const fn new() -> Self {
        Self {
            entries: [const { None }; CAPACITY],
        }
    }

    pub(crate) fn accepts(&self) -> bool {
        CAPACITY != 0 && self.entries.iter().all(Option::is_none)
    }
}

impl<const CAPACITY: usize> Default for Participants<CAPACITY> {
    fn default() -> Self {
        Self::new()
    }
}

/// The Room had no compatible Ready Unit for the observing dispatcher.
/// A change requests a fresh observation under Room protection.
pub struct IdleObservation {
    ready_revision: &'static AtomicU64,
    observed: u64,
    local: PhantomData<*mut ()>,
}

impl IdleObservation {
    /// Check for a Ready publication with one atomic read.
    /// Exhaustion conservatively requests a recheck.
    pub fn changed(&self) -> bool {
        self.observed == u64::MAX || self.ready_revision.load(Acquire) != self.observed
    }
}

pub(crate) struct RoomState {
    pub(super) units: &'static mut [Option<UnitEntry>],
    pub(super) participants: &'static mut [Option<Participant>],
    first_ready: Option<usize>,
    last_ready: Option<usize>,
    ready_revision: &'static AtomicU64,
    next_admission: Option<AdmissionId>,
    next_participation: Option<NonZeroU64>,
}

impl RoomState {
    pub(super) fn new<const ADMISSIONS: usize, const PARTICIPANTS: usize>(
        admissions: &'static mut Admissions<ADMISSIONS>,
        participants: &'static mut Participants<PARTICIPANTS>,
    ) -> Self {
        assert!(admissions.accepts() && participants.accepts());
        Self {
            units: &mut admissions.units,
            participants: &mut participants.entries,
            first_ready: None,
            last_ready: None,
            ready_revision: &admissions.ready_revision,
            next_admission: Some(AdmissionId(NonZeroU64::MIN)),
            next_participation: Some(NonZeroU64::MIN),
        }
    }

    /// Called after the trusted entry has established the Executor.
    pub(crate) fn attach(&mut self, processor: ProcessorId) -> Result<(), Error> {
        let position = self.attachment_position(processor)?;
        self.install_participant(position, Participant::new(processor, position.round));
        Ok(())
    }

    pub(crate) fn attachment_position(
        &self,
        processor: ProcessorId,
    ) -> Result<ParticipationId, Error> {
        if self.participation(processor).is_some() {
            return Err(Error::Busy);
        }
        let slot = self
            .participants
            .iter()
            .position(Option::is_none)
            .ok_or(Error::Capacity)?;
        let round = self.next_participation.ok_or(Error::Capacity)?;
        Ok(ParticipationId { slot, round })
    }

    pub(super) fn install_participant(&mut self, id: ParticipationId, participant: Participant) {
        debug_assert_eq!(self.next_participation, Some(id.round));
        debug_assert!(self.participants[id.slot].is_none());
        self.participants[id.slot] = Some(participant);
        self.next_participation = id.round.checked_add(1);
    }

    pub(crate) fn submit(
        &mut self,
        unit: UnitId,
        processors: Processors,
        queue: Queue,
    ) -> Result<AdmissionId, Error> {
        if self.admitted(unit) {
            return Err(Error::Busy);
        }
        if let Queue::Funded(id) = queue {
            self.check_funded_admission(id)?;
        }
        // Ready preserves placement even before a target participates.
        let slot = self
            .units
            .iter()
            .position(Option::is_none)
            .ok_or(Error::Capacity)?;
        let admission = self.next_admission.ok_or(Error::Capacity)?;
        self.next_admission = admission.0.checked_add(1).map(AdmissionId);
        self.units[slot] = Some(UnitEntry {
            unit,
            admission,
            processors,
            queue,
            placement: Placement::Ready(Ready::new(OccupancyId(NonZeroU64::MIN))),
            withdrawing: false,
            funded_stack: super::FundedStack::Unentered,
        });
        self.enqueue(slot);
        Ok(admission)
    }

    fn ready_mut(&mut self, slot: usize) -> &mut Ready {
        let entry = self.units[slot].as_mut().expect("indexed admission");
        let Placement::Ready(ready) = &mut entry.placement else {
            unreachable!("indexed Ready placement");
        };
        ready
    }

    pub(super) fn enqueue(&mut self, slot: usize) {
        let previous = self.last_ready.replace(slot);
        self.ready_mut(slot).previous = previous;
        if let Some(previous) = previous {
            self.ready_mut(previous).next = Some(slot);
        } else {
            self.first_ready = Some(slot);
        }
        self.notify_dispatchers();
    }

    /// The caller consumes or replaces this Ready placement in the same Turn.
    pub(super) fn unlink_ready(&mut self, slot: usize) {
        let Ready { previous, next, .. } = *self.ready_mut(slot);
        if let Some(previous) = previous {
            self.ready_mut(previous).next = next;
        } else {
            self.first_ready = next;
        }
        if let Some(next) = next {
            self.ready_mut(next).previous = previous;
        } else {
            self.last_ready = previous;
        }
    }

    pub(super) fn notify_dispatchers(&self) {
        let revision = self.ready_revision.load(Relaxed);
        self.ready_revision
            .store(revision.saturating_add(1), Release);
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
        self.units[slot] = None;
    }

    fn unit_slot(&self, unit: UnitId) -> Option<usize> {
        self.units
            .iter()
            .position(|slot| slot.as_ref().is_some_and(|entry| entry.unit == unit))
    }

    fn ready_id(&self, slot: usize) -> Result<OccupancyId, Error> {
        match self.units[slot]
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
        self.units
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
        let entry = self.units[slot].as_mut().expect("original admission");
        match &mut entry.placement {
            Placement::Ready(ready) if stoppable || ready.id.0 == NonZeroU64::MIN => {
                self.release_ready(slot);
                Ok(())
            }
            Placement::Occupied { leave: None, .. } if stoppable => Ok(()),
            Placement::Occupied {
                leave: Some(request @ LeaveRequest::Ready(_)),
                ..
            } if stoppable => {
                *request = LeaveRequest::Release;
                Ok(())
            }
            _ => Err(Error::Busy),
        }
    }

    pub(crate) fn admission(&self, unit: UnitId) -> Option<AdmissionId> {
        let slot = self.unit_slot(unit)?;
        Some(
            self.units[slot]
                .as_ref()
                .expect("original admission")
                .admission,
        )
    }

    pub(crate) fn admitted(&self, unit: UnitId) -> bool {
        self.admission(unit).is_some()
    }

    pub(super) fn participation(&self, processor: ProcessorId) -> Option<ParticipationId> {
        self.participants
            .iter()
            .enumerate()
            .find_map(|(slot, entry)| {
                let participant = entry.as_ref()?;
                (participant.processor == processor).then_some(ParticipationId {
                    slot,
                    round: participant.round,
                })
            })
    }

    pub(super) fn available(
        &self,
        processor: ProcessorId,
        queue: Queue,
    ) -> Result<ParticipationId, Error> {
        let participation = self.participation(processor).ok_or(Error::Unsupported)?;
        let participant = self.participants[participation.slot]
            .as_ref()
            .expect("participant");
        if participant.detaching || participant.occupied.is_some() {
            return Err(Error::Busy);
        }
        if participant.queue != queue {
            return Err(Error::Unsupported);
        }
        Ok(participation)
    }

    pub(super) fn nominate_for(
        &self,
        processor: ProcessorId,
        queue: Queue,
    ) -> Result<Option<DispatchCandidate>, Error> {
        let participation = self.available(processor, queue)?;
        let mut slot = self.first_ready;
        while let Some(index) = slot {
            let entry = self.units[index].as_ref().expect("indexed admission");
            let Placement::Ready(ready) = entry.placement else {
                unreachable!("indexed Ready placement");
            };
            if entry.queue == queue && entry.processors.permits(processor) {
                let occupancy = Occupancy {
                    id: ready.id,
                    unit: entry.unit,
                    admission: entry.admission,
                    processor,
                    participation,
                };
                return Ok(Some(DispatchCandidate {
                    slot: index,
                    occupancy,
                }));
            }
            slot = ready.next;
        }
        Ok(None)
    }

    pub(crate) fn nominate(
        &self,
        processor: ProcessorId,
    ) -> Result<Option<DispatchCandidate>, Error> {
        self.nominate_for(processor, Queue::Ordinary)
    }

    /// Prove the original continuation is inactive before inspecting native
    /// material. The caller keeps this Room Turn until it commits or declines.
    pub(crate) fn check_candidate_ready(&self, candidate: DispatchCandidate) -> Result<(), Error> {
        let original = candidate.occupancy;
        let entry = self
            .units
            .get(candidate.slot)
            .and_then(Option::as_ref)
            .ok_or(Error::Busy)?;
        if entry.unit == original.unit
            && entry.admission == original.admission
            && matches!(entry.placement, Placement::Ready(ready) if ready.id == original.id)
        {
            Ok(())
        } else {
            Err(Error::Busy)
        }
    }

    pub(crate) fn candidate(&self, processor: ProcessorId) -> Result<Option<UnitId>, Error> {
        Ok(self.nominate(processor)?.map(DispatchCandidate::unit))
    }

    pub(crate) fn observe_idle(
        &self,
        processor: ProcessorId,
    ) -> Result<Option<IdleObservation>, Error> {
        Ok(self
            .candidate(processor)?
            .is_none()
            .then(|| IdleObservation {
                ready_revision: self.ready_revision,
                observed: self.ready_revision.load(Relaxed),
                local: PhantomData,
            }))
    }

    pub(crate) fn occupy_candidate(
        &mut self,
        candidate: DispatchCandidate,
        will_resume: bool,
    ) -> Result<Occupancy, Error> {
        self.occupy_nomination(candidate, Queue::Ordinary, will_resume)
    }

    pub(super) fn occupy_nomination(
        &mut self,
        candidate: DispatchCandidate,
        queue: Queue,
        will_resume: bool,
    ) -> Result<Occupancy, Error> {
        if self.nominate_for(candidate.processor(), queue)? != Some(candidate) {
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
        slot: usize,
        occupancy: Occupancy,
        will_resume: bool,
    ) -> Result<Occupancy, Error> {
        if will_resume && occupancy.id.0.checked_add(1).is_none() {
            return Err(Error::Capacity);
        }
        self.unlink_ready(slot);
        self.units[slot].as_mut().expect("original Ready").placement = Placement::Occupied {
            occupancy,
            leave: None,
        };
        self.participants[occupancy.participation.slot]
            .as_mut()
            .expect("original participant")
            .occupied = Some(slot);
        Ok(occupancy)
    }

    pub(crate) fn check_occupied(&self, occupancy: Occupancy) -> Result<(), Error> {
        self.active(occupancy).map(|_| ())
    }

    pub(super) fn active(&self, occupancy: Occupancy) -> Result<usize, Error> {
        let slot = self
            .participants
            .get(occupancy.participation.slot)
            .and_then(Option::as_ref)
            .and_then(|participant| participant.occupied)
            .ok_or(Error::Gone)?;
        let entry = self.units[slot].as_ref().expect("occupied Unit");
        match entry.placement {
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
        let entry = self.units[slot].as_mut().expect("occupied Unit");
        let Placement::Occupied { leave, .. } = &mut entry.placement else {
            unreachable!("validated occupancy");
        };
        if leave.is_some() {
            return Err(Error::Busy);
        }
        *leave = Some(match destination {
            LeaveDestination::Ready => LeaveRequest::Ready(OccupancyId(
                // Exhaustion still permits a terminal leave from this occupancy.
                occupancy.id.0.checked_add(1).ok_or(Error::Capacity)?,
            )),
            LeaveDestination::Wait(registration) => LeaveRequest::Wait {
                park: Park::Deadline(registration),
                next: OccupancyId(occupancy.id.0.checked_add(1).ok_or(Error::Capacity)?),
            },
            LeaveDestination::Observe(wait) => {
                if entry.queue != Queue::Ordinary {
                    return Err(Error::Unsupported);
                }
                LeaveRequest::Wait {
                    park: Park::Observed(wait),
                    next: OccupancyId(occupancy.id.0.checked_add(1).ok_or(Error::Capacity)?),
                }
            }
            LeaveDestination::Release => LeaveRequest::Release,
        });
        Ok(())
    }

    /// An ordinary departure may never consume an outstanding funded Charge.
    pub(crate) fn check_unfunded(&self, occupancy: Occupancy) -> Result<(), Error> {
        self.check_occupied(occupancy)?;
        let participant = self.participants[occupancy.participation.slot]
            .as_ref()
            .expect("participant");
        if participant.queue != Queue::Ordinary {
            return Err(Error::Unsupported);
        }
        Ok(())
    }

    /// Commit only after the original queue's complete departure contract
    /// has been checked under the same Room protection.
    pub(super) fn commit_leave(&mut self, occupancy: Occupancy) -> Result<(), Error> {
        let slot = self.active(occupancy)?;
        let entry = self.units[slot].as_mut().expect("occupied Unit");
        let Placement::Occupied { leave, .. } = entry.placement else {
            unreachable!("validated occupancy");
        };
        match leave.ok_or(Error::State)? {
            LeaveRequest::Ready(next) => {
                entry.placement = Placement::Ready(Ready::new(next));
                self.enqueue(slot);
            }
            LeaveRequest::Release => self.units[slot] = None,
            LeaveRequest::Wait { park, next } => {
                entry.placement = Placement::Waiting {
                    occupancy,
                    park,
                    next,
                };
            }
        }
        self.participants[occupancy.participation.slot]
            .as_mut()
            .expect("participant")
            .occupied = None;
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/room/state.rs"]
mod tests;
