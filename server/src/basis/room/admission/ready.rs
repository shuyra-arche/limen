//! Class-local FIFO membership and the original idle observation.

use super::super::{
    Class, Error, Gate, Occupancy, OccupancyId, ParticipationId, Placement, Room, RoomState,
};
use crate::{
    basis::unit::UnitId,
    metal::{
        identity::treaty::Slot,
        processor::treaty::{DispatchSet, ProcessorId},
    },
};
use core::{
    marker::PhantomData,
    sync::atomic::{
        AtomicU64,
        Ordering::{Acquire, Relaxed, Release},
    },
};

#[derive(Clone, Copy)]
pub(in crate::basis::room) struct Ready {
    pub(in crate::basis::room) id: OccupancyId,
    previous: Option<Slot>,
    next: Option<Slot>,
}

impl Ready {
    pub(in crate::basis::room) fn new(id: OccupancyId) -> Self {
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
    pub(in crate::basis::room) slot: Slot,
    pub(in crate::basis::room) occupancy: Occupancy,
}

impl DispatchCandidate {
    pub(crate) fn unit(self) -> UnitId {
        self.occupancy.unit
    }

    pub(in crate::basis::room) fn processor(self) -> ProcessorId {
        self.occupancy.processor
    }

    pub(in crate::basis::room) fn participation(self) -> ParticipationId {
        self.occupancy.participation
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

/// A single class's intrusive Ready chain. The links are owned by each Ready admission.
pub(in crate::basis::room) struct ReadyList {
    first: Option<Slot>,
    last: Option<Slot>,
}

impl ReadyList {
    pub(in crate::basis::room) const fn new() -> Self {
        Self {
            first: None,
            last: None,
        }
    }

    pub(in crate::basis::room) fn is_empty(&self) -> bool {
        self.first.is_none() && self.last.is_none()
    }
}

pub(in crate::basis::room) struct ReadyIndex {
    ordinary: ReadyList,
    revision: &'static AtomicU64,
}

impl ReadyIndex {
    pub(in crate::basis::room) fn new(revision: &'static AtomicU64) -> Self {
        Self {
            ordinary: ReadyList::new(),
            revision,
        }
    }
}

impl RoomState {
    fn ready_list(&self, class: Class) -> &ReadyList {
        match class {
            Class::Ordinary => &self.ready.ordinary,
            Class::Funded(id) => &self.fund_for(id).expect("original Fund").ready,
        }
    }

    fn ready_list_mut(&mut self, class: Class) -> &mut ReadyList {
        match class {
            Class::Ordinary => &mut self.ready.ordinary,
            Class::Funded(id) => &mut self.fund_for_mut(id).expect("original Fund").ready,
        }
    }

    fn ready_mut(&mut self, slot: Slot) -> &mut Ready {
        let entry = self.admissions.get_mut(slot);
        let Placement::Ready(ready) = &mut entry.placement else {
            unreachable!("indexed Ready placement");
        };
        ready
    }

    pub(in crate::basis::room) fn enqueue(&mut self, slot: Slot) {
        let admission = self.admissions.get(slot);
        assert_eq!(admission.gate, Gate::Opened);
        let class = admission.class();
        let ready = self.ready_mut(slot);
        assert!(ready.previous.is_none() && ready.next.is_none());
        let list = self.ready_list_mut(class);
        assert_ne!(list.first, Some(slot));
        assert_ne!(list.last, Some(slot));
        let previous = list.last.replace(slot);
        self.ready_mut(slot).previous = previous;
        if let Some(previous) = previous {
            let predecessor = self.ready_mut(previous);
            assert!(predecessor.next.is_none());
            predecessor.next = Some(slot);
        } else {
            self.ready_list_mut(class).first = Some(slot);
        }
        self.notify_dispatchers();
    }

    /// The caller consumes or replaces this Ready placement in the same Turn.
    pub(in crate::basis::room) fn unlink_ready(&mut self, slot: Slot) {
        let class = self.admissions.get(slot).class();
        let Ready { previous, next, .. } = *self.ready_mut(slot);
        if let Some(previous) = previous {
            let predecessor = self.ready_mut(previous);
            assert_eq!(predecessor.next, Some(slot));
            predecessor.next = next;
        } else {
            let list = self.ready_list_mut(class);
            assert_eq!(list.first, Some(slot));
            list.first = next;
        }
        if let Some(next) = next {
            let successor = self.ready_mut(next);
            assert_eq!(successor.previous, Some(slot));
            successor.previous = previous;
        } else {
            let list = self.ready_list_mut(class);
            assert_eq!(list.last, Some(slot));
            list.last = previous;
        }
    }

    pub(in crate::basis::room) fn notify_dispatchers(&self) {
        let revision = self.ready.revision.load(Relaxed);
        self.ready
            .revision
            .store(revision.saturating_add(1), Release);
    }

    pub(in crate::basis::room) fn nominate_for(
        &self,
        processor: ProcessorId,
        class: Class,
    ) -> Result<Option<DispatchCandidate>, Error> {
        let participation = self.available(processor, class)?;
        let mut slot = self.ready_list(class).first;
        while let Some(index) = slot {
            let entry = self.admissions.get(index);
            let Placement::Ready(ready) = entry.placement else {
                unreachable!("indexed Ready placement");
            };
            debug_assert_eq!(entry.class(), class);
            debug_assert_eq!(entry.gate, Gate::Opened);
            if entry.gate == Gate::Opened && entry.processors.permits(processor) {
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
        self.nominate_for(processor, Class::Ordinary)
    }

    /// Recheck the exact Ready and its original eligible participant before
    /// inspecting native material. The caller keeps this Room Turn until
    /// it commits or declines. Final nomination still checks FIFO order.
    pub(crate) fn check_candidate_ready(&self, candidate: DispatchCandidate) -> Result<(), Error> {
        let original = candidate.occupancy;
        let entry = self.admissions.at(candidate.slot).ok_or(Error::Busy)?;
        let participant = self
            .participants
            .original(original.participation)
            .map_err(|_| Error::Busy)?;
        if entry.unit == original.unit
            && entry.admission == original.admission
            && entry.gate == Gate::Opened
            && matches!(entry.placement, Placement::Ready(ready) if ready.id == original.id)
            && participant.processor == original.processor
            && participant.gate == Gate::Opened
            && participant.occupied.is_none()
            && participant.class() == entry.class()
            && entry.processors.permits(original.processor)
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
                ready_revision: self.ready.revision,
                observed: self.ready.revision.load(Relaxed),
                local: PhantomData,
            }))
    }
}

impl Room {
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
}
