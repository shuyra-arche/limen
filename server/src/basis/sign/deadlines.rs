//! Clock registrations, ordered scheduled deadlines and retained due work.

use core::{num::NonZeroU64, ptr};

use super::{TockId, WaitSetId};
use crate::utils::{
    identity::treaty::{InlineTable, Key, ReserveError},
    index::list::{Fifo, Neighbours},
};

/// One timed wait in the Sign that issued it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DeadlineId(Key<usize, NonZeroU64>);

impl DeadlineId {
    fn slot(self) -> usize {
        self.0.slot()
    }
}

impl From<ReserveError> for Failure {
    fn from(error: ReserveError) -> Self {
        match error {
            ReserveError::IdentityExhausted => Self::IdentityExhausted,
            ReserveError::Capacity | ReserveError::OutputOccupied => Self::Capacity,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    Capacity,
    IdentityExhausted,
    Gone,
    NotDue,
    AlreadyDue,
}

#[derive(Clone, Copy)]
enum Position {
    Scheduled(usize),
    Due(Neighbours<usize>),
}

struct Entry<Target> {
    target: Target,
    deadline: u64,
    position: Position,
    observation: Option<TockId>,
}

/// The heap and Due list share the same preallocated slots.
/// The owner provides the exact target and count of its original clock.
pub(crate) struct Deadlines<Target, const CAPACITY: usize> {
    slots: InlineTable<Entry<Target>, CAPACITY, NonZeroU64>,
    heap: [usize; CAPACITY],
    scheduled: usize,
    due: Fifo<usize>,
    // One mixed comparator service covers an observation owner and ordinary
    // deadline-only registrations. Keep the binding until the last finite
    // Tock's target accepts settlement.
    owner: Option<(WaitSetId, usize)>,
}

/// An unpublished deadline borrows the index until the target accepts it.
/// No discovery or slot reuse can intervene before commitment or rollback.
#[must_use]
pub(crate) struct Reservation<'a, Target: Copy + Eq, const N: usize> {
    index: Option<&'a mut Deadlines<Target, N>>,
    id: DeadlineId,
}

impl<Target: Copy + Eq, const N: usize> Reservation<'_, Target, N> {
    pub(crate) fn id(&self) -> DeadlineId {
        self.id
    }

    pub(crate) fn commit(mut self) -> DeadlineId {
        self.index = None;
        self.id
    }
}

impl<Target: Copy + Eq, const N: usize> Drop for Reservation<'_, Target, N> {
    fn drop(&mut self) {
        if let Some(index) = self.index.take() {
            let target = index.entry(self.id.slot()).target;
            index.unarm(self.id, target).expect("unpublished deadline");
        }
    }
}

impl<Target: Copy + Eq, const CAPACITY: usize> Deadlines<Target, CAPACITY> {
    pub(in crate::basis) const fn new() -> Self {
        Self {
            slots: InlineTable::inline(),
            heap: [0; CAPACITY],
            scheduled: 0,
            due: Fifo::new(),
            owner: None,
        }
    }

    pub(crate) fn accepts_owner(&self, owner: WaitSetId) -> bool {
        self.owner.is_none_or(|(original, _)| original == owner)
    }

    pub(crate) fn mixed(&self) -> bool {
        self.owner.is_some()
    }

    pub(crate) fn check_capacity(&self) -> Result<(), Failure> {
        self.slots.check_reserve(1).map_err(Failure::from)
    }

    pub(crate) fn reserve(
        &mut self,
        target: Target,
        deadline: u64,
    ) -> Result<Reservation<'_, Target, CAPACITY>, Failure> {
        let id = self.arm(target, deadline)?;
        Ok(Reservation {
            index: Some(self),
            id,
        })
    }

    pub(in crate::basis) fn arm(
        &mut self,
        target: Target,
        deadline: u64,
    ) -> Result<DeadlineId, Failure> {
        self.insert(target, deadline, None)
    }

    pub(crate) fn arm_observation(
        &mut self,
        target: Target,
        deadline: u64,
        wait: TockId,
    ) -> Result<DeadlineId, Failure> {
        if !self.accepts_owner(wait.owner()) {
            return Err(Failure::Gone);
        }
        let registration = self.insert(target, deadline, Some(wait))?;
        let (_, count) = self.owner.get_or_insert((wait.owner(), 0));
        *count += 1;
        Ok(registration)
    }

    /// The original source just retired this exact finite Tock under the same
    /// joint protection. Its deadline may have been unregistered before
    /// Vacate, but the original comparator service still owed delivery.
    pub(crate) fn finish_observation(&mut self, wait: TockId) {
        let (owner, count) = self.owner.as_mut().expect("original finite source");
        assert_eq!(*owner, wait.owner());
        *count -= 1;
        if *count == 0 {
            self.owner = None;
        }
    }

    fn insert(
        &mut self,
        target: Target,
        deadline: u64,
        observation: Option<TockId>,
    ) -> Result<DeadlineId, Failure> {
        let key = self.slots.next_key()?;
        let slot = key.slot();
        let position = self.scheduled;
        self.slots.publish_next(
            key,
            Entry {
                target,
                deadline,
                position: Position::Scheduled(position),
                observation,
            },
        );
        self.heap[position] = slot;
        self.scheduled += 1;
        self.sift_up(position);
        Ok(self.id(key))
    }

    fn id(&self, key: Key<(), NonZeroU64>) -> DeadlineId {
        DeadlineId(key.in_scope(ptr::from_ref(self).addr()))
    }

    pub(crate) fn observation(
        &self,
        id: DeadlineId,
        target: Target,
    ) -> Result<Option<TockId>, Failure> {
        Ok(self.original(id, target)?.observation)
    }

    pub(crate) fn earliest(&self) -> Option<u64> {
        (self.scheduled != 0).then(|| self.entry(self.heap[0]).deadline)
    }

    /// Transfer at most the supplied number of reached deadlines into the
    /// original Due list. A comparison IRQ alone never calls this transition.
    pub(crate) fn discover_due(&mut self, lower: u64, budget: usize) -> usize {
        let mut discovered = 0;
        while discovered < budget && self.earliest().is_some_and(|deadline| deadline <= lower) {
            let slot = self.remove_scheduled(0);
            self.append_due(slot);
            discovered += 1;
        }
        discovered
    }

    pub(crate) fn due(&self) -> Option<(DeadlineId, Target, u64)> {
        let (key, entry) = self
            .slots
            .published_at(self.due.first()?)
            .expect("original Due deadline slot");
        Some((self.id(key), entry.target, entry.deadline))
    }

    pub(in crate::basis) fn check_due(
        &self,
        id: DeadlineId,
        target: Target,
    ) -> Result<(), Failure> {
        match self.original(id, target)?.position {
            Position::Due(_) => Ok(()),
            Position::Scheduled(_) => Err(Failure::NotDue),
        }
    }

    /// Move a still-unsettled candidate behind the other Due candidates.
    pub(crate) fn rotate_due(&mut self, id: DeadlineId, target: Target) -> Result<(), Failure> {
        self.check_due(id, target)?;
        if self.due.last() != Some(id.slot()) {
            self.unlink_due(id.slot());
            self.append_due(id.slot());
        }
        Ok(())
    }

    /// Consume the original index registration after the Room timeout commits
    /// under the same protected transition.
    pub(crate) fn retire_due(&mut self, id: DeadlineId, target: Target) -> Result<(), Failure> {
        self.check_due(id, target)?;
        self.unlink_due(id.slot());
        self.recycle(id);
        Ok(())
    }

    /// Withdraw a scheduled Arm when its joint Room publication cannot commit.
    fn unarm(&mut self, id: DeadlineId, target: Target) -> Result<(), Failure> {
        let Position::Scheduled(position) = self.original(id, target)?.position else {
            return Err(Failure::AlreadyDue);
        };
        self.remove_scheduled(position);
        self.recycle(id);
        Ok(())
    }

    /// Remove the exact original registration from either discovery position.
    /// The caller commits the original target's cancellation or other winning
    /// result under the same protection; this index does not decide an outcome.
    pub(crate) fn withdraw(&mut self, id: DeadlineId, target: Target) -> Result<(), Failure> {
        match self.original(id, target)?.position {
            Position::Scheduled(position) => {
                self.remove_scheduled(position);
            }
            Position::Due(_) => self.unlink_due(id.slot()),
        }
        self.recycle(id);
        Ok(())
    }

    fn recycle(&mut self, id: DeadlineId) {
        self.slots
            .remove_settled(id.0.local())
            .expect("original deadline");
    }

    fn original(&self, id: DeadlineId, target: Target) -> Result<&Entry<Target>, Failure> {
        if id.0.scope() != ptr::from_ref(self).addr() {
            return Err(Failure::Gone);
        }
        self.slots
            .get(id.0.local())
            .filter(|entry| entry.target == target)
            .ok_or(Failure::Gone)
    }

    fn entry(&self, slot: usize) -> &Entry<Target> {
        self.slots
            .published_at(slot)
            .expect("original armed deadline slot")
            .1
    }

    fn entry_mut(&mut self, slot: usize) -> &mut Entry<Target> {
        self.slots
            .published_at_mut(slot)
            .expect("original armed deadline slot")
    }

    fn precedes(&self, left: usize, right: usize) -> bool {
        let left = self.heap[left];
        let right = self.heap[right];
        (self.entry(left).deadline, left) < (self.entry(right).deadline, right)
    }

    fn move_scheduled(&mut self, position: usize, slot: usize) {
        self.heap[position] = slot;
        self.entry_mut(slot).position = Position::Scheduled(position);
    }

    fn swap_scheduled(&mut self, left: usize, right: usize) {
        let left_slot = self.heap[left];
        let right_slot = self.heap[right];
        self.move_scheduled(left, right_slot);
        self.move_scheduled(right, left_slot);
    }

    fn sift_up(&mut self, mut position: usize) {
        while position != 0 {
            let parent = (position - 1) / 2;
            if !self.precedes(position, parent) {
                break;
            }
            self.swap_scheduled(position, parent);
            position = parent;
        }
    }

    fn sift_down(&mut self, mut position: usize) {
        while position < self.scheduled / 2 {
            let mut child = position * 2 + 1;
            let right = child + 1;
            if right < self.scheduled && self.precedes(right, child) {
                child = right;
            }
            if !self.precedes(child, position) {
                break;
            }
            self.swap_scheduled(position, child);
            position = child;
        }
    }

    fn remove_scheduled(&mut self, position: usize) -> usize {
        let slot = self.heap[position];
        self.scheduled -= 1;
        if position < self.scheduled {
            let replacement = self.heap[self.scheduled];
            self.move_scheduled(position, replacement);
            if position != 0 && self.precedes(position, (position - 1) / 2) {
                self.sift_up(position);
            } else {
                self.sift_down(position);
            }
        }
        slot
    }

    fn due_links(
        slots: &mut InlineTable<Entry<Target>, CAPACITY, NonZeroU64>,
        slot: usize,
    ) -> &mut Neighbours<usize> {
        let entry = slots.published_at_mut(slot).expect("original Due member");
        let Position::Due(links) = &mut entry.position else {
            unreachable!("original Due position");
        };
        links
    }

    fn append_due(&mut self, slot: usize) {
        let links = self.due.append(&mut self.slots, slot, Self::due_links);
        self.entry_mut(slot).position = Position::Due(links);
    }

    fn unlink_due(&mut self, slot: usize) {
        self.due.unlink(&mut self.slots, slot, Self::due_links);
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/sign/deadlines.rs"]
mod tests;
