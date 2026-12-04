//! FIFO head and reservation capacity under the original queue Turn.

use core::ptr;

use crate::{
    basis::sign::{ObservationOwner, Tocks, WaitOutcome},
    metal::sync::treaty::{TurnAccess, TurnLock, TurnPlan},
};

use super::{
    Error, Queue, QueueId,
    queue::{Entry, State},
};

/// Prepaid local Tocks for one resident queue at a time. Its capacity is
/// supplied independently of message slots and remains resident through
/// source close, revocation and the waiting continuations' actual departure.
pub struct CopyWaits<const CAPACITY: usize, Target> {
    pub(crate) tocks: TurnLock<Tocks<Target, CAPACITY>>,
}

impl<const W: usize, Target: Copy + Eq> CopyWaits<W, Target> {
    pub const fn new() -> Self {
        Self {
            tocks: TurnLock::new(Tocks::new()),
        }
    }

    pub(crate) fn identity(&self, queue: QueueId) -> ObservationOwner {
        ObservationOwner::Copy {
            queue,
            owner: self.owner(),
        }
    }

    pub(crate) fn owner(&self) -> usize {
        ptr::from_ref(self).addr()
    }
}

impl<const W: usize, Target: Copy + Eq> Default for CopyWaits<W, Target> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> Queue<N> {
    pub(crate) fn plan_observation<'a>(&'a self, plan: &mut TurnPlan<'a, '_>) {
        plan.insert(&self.0).expect("original Copy source");
    }

    /// Observe only the current FIFO head. A queued successor, unpublished
    /// reservation or an existing Claim does not satisfy a new Pull.
    pub(crate) fn observation(
        &self,
        held: &mut TurnAccess<'_>,
        id: QueueId,
        owner: usize,
    ) -> Result<Option<WaitOutcome>, Error> {
        let state = self.observed(held, id, owner)?;
        if state.closing() {
            return Ok(Some(WaitOutcome::SourceShut));
        }
        let Some(head) = state.front(id) else {
            return Ok(None);
        };
        Ok(
            matches!(state.position(head)?.entry, Entry::Published(_))
                .then_some(WaitOutcome::Event),
        )
    }

    pub(crate) fn push_observation(
        &self,
        held: &mut TurnAccess<'_>,
        id: QueueId,
        owner: usize,
        length: usize,
    ) -> Result<Option<WaitOutcome>, Error> {
        let state = self.observed(held, id, owner)?;
        if state.closing() {
            return Ok(Some(WaitOutcome::SourceShut));
        }
        Ok(state
            .reservation(length)?
            .is_some()
            .then_some(WaitOutcome::Event))
    }

    pub(crate) fn check_observation(
        &self,
        held: &mut TurnAccess<'_>,
        id: QueueId,
        owner: usize,
    ) -> Result<(), Error> {
        self.observed(held, id, owner).map(|_| ())
    }

    fn observed<'a>(
        &'a self,
        held: &'a mut TurnAccess<'_>,
        id: QueueId,
        owner: usize,
    ) -> Result<&'a mut State<N>, Error> {
        let state = self.locked(held, id)?;
        if state
            .observers
            .is_some_and(|(original, _)| original != owner)
        {
            return Err(Error::Busy);
        }
        Ok(state)
    }

    /// Only the jointly preflighted Arm of an exact local Tock can retain
    /// this queue generation. All readiness remains in the actual FIFO.
    pub(crate) fn retain_observation(&self, held: &mut TurnAccess<'_>, id: QueueId, owner: usize) {
        let state = self.locked(held, id).expect("preflighted Copy queue");
        let (original, count) = state.observers.get_or_insert((owner, 0));
        assert_eq!(*original, owner);
        *count += 1;
    }

    pub(crate) fn release_observation(&self, held: &mut TurnAccess<'_>, id: QueueId, owner: usize) {
        let state = self.locked(held, id).expect("retained Copy queue");
        let (original, count) = state.observers.as_mut().expect("original observations");
        assert_eq!(*original, owner);
        *count -= 1;
        if *count == 0 {
            state.observers = None;
        }
    }
}
