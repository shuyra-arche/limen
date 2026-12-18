//! FIFO head and reservation capacity under the original queue Turn.

use core::ptr;

use crate::{
    basis::{
        pend::{HoldingAccess, Registration},
        sign::{
            LocalTable, Member, RegistrationId, Registrations, SourceId, WaitError, WaitOutcome,
        },
    },
    utils::sync::treaty::{TurnAccess, TurnAcquireError, TurnLock, TurnMode, TurnPlan},
};

use crate::basis::copy::{
    Error, MessageId, Permit, Queue, QueueId, Rights, message::Message, queue::State,
};

/// Prepaid source registrations for one resident queue at a time. Its capacity is
/// supplied independently of message slots and remains resident through
/// source close, revocation and the waiting continuations' actual departure.
pub struct CopyWaits<const CAPACITY: usize> {
    links: TurnLock<Registrations<CAPACITY>>,
}

impl<const W: usize> CopyWaits<W> {
    pub const fn new() -> Self {
        Self {
            links: TurnLock::new(Registrations::new()),
        }
    }

    fn identity(&self, queue: QueueId) -> SourceId {
        SourceId {
            address: queue.position,
            generation: queue.generation.into(),
        }
    }

    pub(crate) fn owner(&self) -> usize {
        ptr::from_ref(self).addr()
    }

    pub(crate) fn plan<'a>(&'a self, plan: &mut TurnPlan<'a, '_>) {
        plan.insert(&self.links).expect("Copy observation owner");
    }

    pub(crate) fn reserve(
        &self,
        held: &mut TurnAccess<'_>,
        id: QueueId,
        member: Member,
    ) -> Result<RegistrationId, WaitError> {
        held.access(&self.links)
            .expect("Copy observation owner")
            .reserve(self.identity(id), member)
    }

    pub(crate) fn local<'a>(&'a self, held: &'a mut TurnAccess<'_>) -> &'a mut dyn LocalTable {
        held.access(&self.links).expect("Copy observation owner")
    }

    pub(crate) fn locate(
        &self,
        local: RegistrationId,
        member: Member,
    ) -> Result<Result<Option<Registration>, WaitError>, TurnAcquireError> {
        self.links
            .acquire(|table| table.linked_grant(local, member))
    }
}

impl<const W: usize> Default for CopyWaits<W> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> Queue<N> {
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
        Ok(matches!(state.entry(head)?, Message::Published(_)).then_some(WaitOutcome::Event))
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
        state.check_observer(owner)?;
        Ok(state)
    }

    /// Only the jointly preflighted Arm of an exact source registration can retain
    /// this queue generation. All readiness remains in the actual FIFO.
    pub(crate) fn retain_observation(&self, held: &mut TurnAccess<'_>, id: QueueId, owner: usize) {
        let state = self.locked(held, id).expect("preflighted Copy queue");
        state.retain_observer(owner);
    }

    pub(crate) fn release_observation(&self, held: &mut TurnAccess<'_>, id: QueueId, owner: usize) {
        let state = self.locked(held, id).expect("retained Copy queue");
        state.release_observer(owner);
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QueueObservation {
    Empty,
    Waiting,
    Ready { message: MessageId, length: usize },
    Claimed,
    Retiring,
}

impl<const N: usize> Queue<N> {
    pub fn peek(
        &self,
        id: QueueId,
        permit: HoldingAccess<Permit>,
        mode: TurnMode,
    ) -> Result<QueueObservation, Error> {
        self.with_right(id, permit, Rights::PEEK, mode, |state| {
            if state.closing() {
                return Ok(QueueObservation::Retiring);
            }
            let Some(key) = state.front(id) else {
                return Ok(QueueObservation::Empty);
            };
            Ok(match *state.entry(key)? {
                Message::Reserved { .. } => QueueObservation::Waiting,
                Message::Published(message) => QueueObservation::Ready {
                    message: MessageId::at(key),
                    length: message.payload.length(),
                },
                Message::Claimed(..) => QueueObservation::Claimed,
            })
        })
    }
}
