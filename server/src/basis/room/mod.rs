//! Bounded Executor participation, Unit admission and exact execution occupancy.

use core::{
    marker::PhantomData,
    num::NonZeroU64,
    sync::atomic::{
        AtomicU64,
        Ordering::{Acquire, Relaxed, Release},
    },
};

use super::{
    sign::TockId,
    unit::{Queue, Scope as UnitScope, UnitId},
};
use crate::metal::{
    processor::treaty::{DispatchError, DispatchIdentity, DispatchSet, LeaveReceipt, ProcessorId},
    sync::treaty::{TurnAcquireError, TurnLock},
};

mod fund;
use fund::Fund;
pub(crate) use fund::Schedule;
pub use fund::{ChargeSettlement, FundId, PeriodKey, PeriodRecord, PeriodSettlement};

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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquire(TurnAcquireError),
    Dispatcher(DispatchError),
    Busy,
    Capacity,
    Gone,
    State,
    Unsupported,
    Budget,
    Timing,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AdmissionId(NonZeroU64);

// Participants do not detach or reuse slots in the cooperative Room.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ParticipationId(usize);

// This sequence is scoped by the admission in Occupancy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct OccupancyId(NonZeroU64);

/// One dispatch of an admitted Unit on a participating processor.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Occupancy {
    id: OccupancyId,
    unit: UnitId,
    admission: AdmissionId,
    processor: ProcessorId,
    participation: ParticipationId,
}

impl Occupancy {
    pub fn unit(self) -> UnitId {
        self.unit
    }

    pub fn admission(self) -> AdmissionId {
        self.admission
    }

    pub fn processor(self) -> usize {
        self.processor.get()
    }
}

#[derive(Clone, Copy)]
pub(crate) enum LeaveDestination {
    Ready,
    Wait(TockId),
    Release,
}

#[derive(Clone, Copy)]
enum LeaveRequest {
    Ready(OccupancyId),
    Wait { tock: TockId, next: OccupancyId },
    Release,
}

#[derive(Clone, Copy)]
enum Placement {
    Ready(OccupancyId),
    Occupied {
        occupancy: Occupancy,
        leave: Option<LeaveRequest>,
    },
    Waiting {
        occupancy: Occupancy,
        tock: TockId,
        next: OccupancyId,
    },
}

struct UnitEntry {
    unit: UnitId,
    admission: AdmissionId,
    processors: Processors,
    queue: Queue,
    placement: Placement,
}

struct Participant {
    processor: ProcessorId,
    occupied: Option<usize>,
    queue: Queue,
    fund: Option<Fund>,
}

impl Participant {
    const fn new(processor: ProcessorId) -> Self {
        Self {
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
    ready: [usize; CAPACITY],
    ready_revision: AtomicU64,
}

impl<const CAPACITY: usize> Admissions<CAPACITY> {
    pub const fn new() -> Self {
        Self {
            units: [const { None }; CAPACITY],
            ready: [0; CAPACITY],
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

/// Independently supplied admissions and participants for one dispatcher scope.
pub struct Room {
    pub(crate) state: TurnLock<RoomState>,
    pub(crate) dispatchers: DispatchIdentity,
    pub(crate) settlement_nodes: usize,
    unit_scope: UnitScope,
}

impl Room {
    pub(crate) fn new<const ADMISSIONS: usize, const PARTICIPANTS: usize>(
        unit_scope: UnitScope,
        dispatchers: DispatchIdentity,
        settlement_nodes: usize,
        admissions: &'static mut Admissions<ADMISSIONS>,
        participants: &'static mut Participants<PARTICIPANTS>,
    ) -> Self {
        Self {
            state: TurnLock::new(RoomState::new(admissions, participants)),
            dispatchers,
            settlement_nodes,
            unit_scope,
        }
    }

    pub(crate) fn check_scope(&self, scope: UnitScope) -> Result<(), Error> {
        if self.unit_scope != scope {
            return Err(Error::Gone);
        }
        Ok(())
    }

    /// Observe the original participant's empty compatible queue. Platforms
    /// use the observation to recheck publication during actual idle wait.
    pub fn observe_idle(
        &self,
        dispatchers: &DispatchSet<Occupancy>,
    ) -> Result<Option<IdleObservation>, Error> {
        let processor = self.local_dispatcher(dispatchers)?;
        self.state
            .acquire(|room| room.observe_idle(processor))
            .map_err(Error::Acquire)?
    }

    fn local_dispatcher(&self, dispatchers: &DispatchSet<Occupancy>) -> Result<ProcessorId, Error> {
        if self.dispatchers != dispatchers.identity() {
            return Err(Error::Dispatcher(DispatchError::Context));
        }
        let (processor, _) = dispatchers
            .current_dispatcher()
            .map_err(Error::Dispatcher)?;
        Ok(processor)
    }
}

pub(crate) struct RoomState {
    units: &'static mut [Option<UnitEntry>],
    participants: &'static mut [Option<Participant>],
    // Both discovery indices point to the UnitEntry that owns the placement.
    ready: &'static mut [usize],
    ready_len: usize,
    ready_revision: &'static AtomicU64,
    next_admission: Option<AdmissionId>,
}

impl RoomState {
    fn new<const ADMISSIONS: usize, const PARTICIPANTS: usize>(
        admissions: &'static mut Admissions<ADMISSIONS>,
        participants: &'static mut Participants<PARTICIPANTS>,
    ) -> Self {
        assert!(admissions.accepts() && participants.accepts());
        Self {
            units: &mut admissions.units,
            participants: &mut participants.entries,
            ready: &mut admissions.ready,
            ready_len: 0,
            ready_revision: &admissions.ready_revision,
            next_admission: Some(AdmissionId(NonZeroU64::MIN)),
        }
    }

    /// Called after the trusted entry has established the Executor.
    pub(crate) fn attach(&mut self, processor: ProcessorId) -> Result<(), Error> {
        let position = self.attachment_position(processor)?;
        self.participants[position.0] = Some(Participant::new(processor));
        Ok(())
    }

    pub(crate) fn attachment_position(
        &self,
        processor: ProcessorId,
    ) -> Result<ParticipationId, Error> {
        if self.participation(processor).is_some() {
            return Err(Error::Busy);
        }
        self.participants
            .iter()
            .position(Option::is_none)
            .map(ParticipationId)
            .ok_or(Error::Capacity)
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
            placement: Placement::Ready(OccupancyId(NonZeroU64::MIN)),
        });
        self.enqueue(slot);
        Ok(admission)
    }

    fn enqueue(&mut self, slot: usize) {
        // Each Ready entry has one index. The admitted slot reserves its space.
        self.ready[self.ready_len] = slot;
        self.ready_len += 1;
        // Room's Turn serializes every Ready publication. Saturation prevents
        // an old idle observation from becoming current again.
        let revision = self.ready_revision.load(Relaxed);
        self.ready_revision
            .store(revision.saturating_add(1), Release);
    }

    /// A Ready placement exists only before first entry or after its original
    /// dispatcher confirmed the departure. An occupied or waiting Unit keeps
    /// its own outstanding leave or wake duty.
    pub(crate) fn cancel_ready(&mut self, unit: UnitId) -> Result<(), Error> {
        let index = self.ready[..self.ready_len]
            .iter()
            .position(|&slot| {
                self.units[slot]
                    .as_ref()
                    .is_some_and(|entry| entry.unit == unit)
            })
            .ok_or(Error::Busy)?;
        let slot = self.ready[index];
        self.units[slot] = None;
        self.ready.copy_within(index + 1..self.ready_len, index);
        self.ready_len -= 1;
        Ok(())
    }

    pub(crate) fn admitted(&self, unit: UnitId) -> bool {
        self.units.iter().flatten().any(|entry| entry.unit == unit)
    }

    fn participation(&self, processor: ProcessorId) -> Option<ParticipationId> {
        self.participants
            .iter()
            .position(|slot| {
                slot.as_ref()
                    .is_some_and(|attached| attached.processor == processor)
            })
            .map(ParticipationId)
    }

    fn available(&self, processor: ProcessorId, queue: Queue) -> Result<ParticipationId, Error> {
        let participation = self.participation(processor).ok_or(Error::Unsupported)?;
        let participant = self.participants[participation.0]
            .as_ref()
            .expect("participant");
        if participant.occupied.is_some() {
            return Err(Error::Busy);
        }
        if participant.queue != queue {
            return Err(Error::Unsupported);
        }
        Ok(participation)
    }

    fn first_ready(&self, processor: ProcessorId, queue: Queue) -> Option<(usize, usize)> {
        self.ready[..self.ready_len]
            .iter()
            .copied()
            .enumerate()
            .find(|&(_, slot)| {
                let entry = self.units[slot].as_ref().expect("ready Unit");
                entry.queue == queue && entry.processors.permits(processor)
            })
    }

    pub(crate) fn candidate(&self, processor: ProcessorId) -> Result<Option<UnitId>, Error> {
        self.candidate_for(processor, Queue::Ordinary)
    }

    fn candidate_for(&self, processor: ProcessorId, queue: Queue) -> Result<Option<UnitId>, Error> {
        self.available(processor, queue)?;
        Ok(self
            .first_ready(processor, queue)
            .map(|(_, slot)| self.units[slot].as_ref().expect("ready Unit").unit))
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

    pub(crate) fn occupy(
        &mut self,
        processor: ProcessorId,
        unit: UnitId,
    ) -> Result<Occupancy, Error> {
        self.occupy_for(processor, unit, Queue::Ordinary, false)
    }

    pub(crate) fn occupy_recoverable(
        &mut self,
        processor: ProcessorId,
        unit: UnitId,
    ) -> Result<Occupancy, Error> {
        self.occupy_for(processor, unit, Queue::Ordinary, true)
    }

    fn occupy_for(
        &mut self,
        processor: ProcessorId,
        unit: UnitId,
        queue: Queue,
        will_resume: bool,
    ) -> Result<Occupancy, Error> {
        let participation = self.available(processor, queue)?;
        let (index, slot) = self.first_ready(processor, queue).ok_or(Error::State)?;
        let entry = self.units[slot].as_mut().expect("ready Unit");
        if entry.unit != unit {
            return Err(Error::State);
        }
        let Placement::Ready(id) = entry.placement else {
            unreachable!("Ready index points to a ready Unit");
        };
        if will_resume && id.0.checked_add(1).is_none() {
            return Err(Error::Capacity);
        }
        let occupancy = Occupancy {
            id,
            unit,
            admission: entry.admission,
            processor,
            participation,
        };
        entry.placement = Placement::Occupied {
            occupancy,
            leave: None,
        };
        self.ready.copy_within(index + 1..self.ready_len, index);
        self.ready_len -= 1;
        self.participants[participation.0]
            .as_mut()
            .expect("participant")
            .occupied = Some(slot);
        Ok(occupancy)
    }

    pub(crate) fn check_occupied(&self, occupancy: Occupancy) -> Result<(), Error> {
        self.active(occupancy).map(|_| ())
    }

    fn active(&self, occupancy: Occupancy) -> Result<usize, Error> {
        let slot = self
            .participants
            .get(occupancy.participation.0)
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
            LeaveDestination::Wait(tock) => LeaveRequest::Wait {
                tock,
                next: OccupancyId(occupancy.id.0.checked_add(1).ok_or(Error::Capacity)?),
            },
            LeaveDestination::Release => LeaveRequest::Release,
        });
        Ok(())
    }

    /// An ordinary departure may never consume an outstanding funded Charge.
    pub(crate) fn check_unfunded(&self, occupancy: Occupancy) -> Result<(), Error> {
        self.check_occupied(occupancy)?;
        let participant = self.participants[occupancy.participation.0]
            .as_ref()
            .expect("participant");
        if participant.queue != Queue::Ordinary {
            return Err(Error::Unsupported);
        }
        Ok(())
    }

    pub(crate) fn vacate(&mut self, receipt: LeaveReceipt<Occupancy>) -> Result<(), Error> {
        self.check_unfunded(receipt.occupancy())?;
        self.commit_leave(receipt)
    }

    /// Commit only after the original queue's complete departure contract
    /// has been checked under the same Room protection.
    fn commit_leave(&mut self, receipt: LeaveReceipt<Occupancy>) -> Result<(), Error> {
        let occupancy = receipt.occupancy();
        let slot = self.active(occupancy)?;
        let entry = self.units[slot].as_mut().expect("occupied Unit");
        let Placement::Occupied { leave, .. } = entry.placement else {
            unreachable!("validated occupancy");
        };
        match leave.ok_or(Error::State)? {
            LeaveRequest::Ready(next) => {
                entry.placement = Placement::Ready(next);
                self.enqueue(slot);
            }
            LeaveRequest::Release => self.units[slot] = None,
            LeaveRequest::Wait { tock, next } => {
                entry.placement = Placement::Waiting {
                    occupancy,
                    tock,
                    next,
                };
            }
        }
        self.participants[occupancy.participation.0]
            .as_mut()
            .expect("participant")
            .occupied = None;
        Ok(())
    }

    #[cfg(target_arch = "riscv64")]
    pub(crate) fn ready_after(&self, original: Occupancy) -> bool {
        self.units.iter().flatten().any(|entry| {
            entry.unit == original.unit
                && entry.admission == original.admission
                && matches!(entry.placement, Placement::Ready(next) if Some(next.0) == original.id.0.checked_add(1))
        })
    }

    /// A previously woken fault lost its eligibility before the next entry.
    /// Its same prepaid admission can return to Waiting with a fresh Tock.
    #[cfg(target_arch = "riscv64")]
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
            tock,
            next,
        };
        self.ready.copy_within(index + 1..self.ready_len, index);
        self.ready_len -= 1;
        Ok(())
    }

    pub(crate) fn settle_timeout(
        &mut self,
        occupancy: Occupancy,
        tock: TockId,
    ) -> Result<(), Error> {
        let slot = self
            .units
            .iter()
            .position(|entry| {
                entry.as_ref().is_some_and(|entry| {
                    entry.unit == occupancy.unit && entry.admission == occupancy.admission
                })
            })
            .ok_or(Error::Gone)?;
        let entry = self.units[slot].as_mut().expect("indexed admission");
        match entry.placement {
            Placement::Occupied {
                occupancy: original,
                leave: Some(LeaveRequest::Wait { tock: waiting, .. }),
            } if original == occupancy && waiting == tock => Err(Error::Busy),
            Placement::Waiting {
                occupancy: original,
                tock: waiting,
                next,
            } if original == occupancy && waiting == tock => {
                entry.placement = Placement::Ready(next);
                self.enqueue(slot);
                Ok(())
            }
            _ => Err(Error::Gone),
        }
    }
}
