//! Resume an accepted close and settle its original obligations.

use crate::metal::memory::allocator::treaty::pool::Pool;

use super::{
    CageLocator, CageOwner, CageStorage, Error, LocalHandle, Ordering, Phase, RECEIVES,
    ReceiveState, SUPPLIED_RECEIVES, Segment, State, TurnMode, TurnWorkspace,
    handle::HandleRelease,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CloseProgress {
    Pending,
    AwaitUse(crate::basis::pend::Sweep),
    Retired,
}

impl State {
    fn receive_capacity(&self) -> usize {
        RECEIVES + SUPPLIED_RECEIVES * usize::from(self.supplied.is_some())
    }
}

impl CageStorage {
    /// Recover accepted closure from the original preallocated position.
    pub fn resume_close(&'static self) -> Result<Option<CageClose>, Error> {
        Ok(self.state.acquire(|state| {
            (state.phase == Phase::Shutting).then(|| {
                CageClose(CageLocator {
                    storage: self,
                    generation: state.generation.expect("original closing cage"),
                })
            })
        })?)
    }
}

impl CageOwner {
    pub fn begin_close(&self) -> Result<(), Error> {
        self.close_distribution()
    }

    pub fn advance_close(&self, mode: TurnMode) -> Result<CloseProgress, Error> {
        CageClose(self.0).advance_close(mode)
    }
}

/// Access to an accepted close in its original Cage generation.
pub struct CageClose(CageLocator);

impl CageClose {
    /// Process one handle, one receive record, or final reclamation. Busy
    /// leaves the original cursor and actual holdings available to a successor.
    pub fn advance_close(&self, mode: TurnMode) -> Result<CloseProgress, Error> {
        let sweep = self.0.advance_object(mode)?;
        match (sweep, self.advance_tables(mode)?) {
            (Some(original), CloseProgress::Pending) => Ok(CloseProgress::AwaitUse(original)),
            (_, progress) => Ok(progress),
        }
    }

    fn advance_tables(&self, mode: TurnMode) -> Result<CloseProgress, Error> {
        let reference = self.0;
        let pending = reference.storage.state.acquire(|state| {
            reference.check(state)?;
            if state.phase != Phase::Shutting {
                return Err(Error::NotShutting);
            }
            let cursor = state.closing_at;
            let receive_capacity = state.receive_capacity();
            let receive = state.receive_positions().nth(cursor);
            if let Some(receive) = receive {
                if let ReceiveState::Reserved(reserved) = receive.state {
                    receive.state = ReceiveState::Cancelled;
                    state.release_reservations(reserved);
                }
                state.closing_at += 1;
                return Ok(CloseStep::Pending);
            }
            if state.retire_abandoned_receive() {
                return Ok(CloseStep::Pending);
            }
            if state.bindings != 0 || reference.storage.borrows.load(Ordering::Acquire) != 0 {
                return Ok(CloseStep::Pending);
            }
            let slot = cursor - receive_capacity;
            let position = state.handle_positions().nth(slot);
            if let Some(position) = position {
                if let Some(holding) = position.observe(reference.position(slot)) {
                    return Ok(CloseStep::Release(HandleRelease {
                        reference,
                        handle: LocalHandle {
                            cage: reference.id(),
                            slot,
                            generation: position.generation().expect("original handle"),
                        },
                        holding,
                    }));
                }
            } else {
                if state
                    .receive_positions()
                    .any(|entry| !matches!(entry.state, ReceiveState::Vacant))
                {
                    return Ok(CloseStep::Pending);
                }
                if state.objects.iter().any(Option::is_some) {
                    return Ok(CloseStep::Pending);
                }
                if let Some(segment) = state.supplied.as_ref() {
                    return Ok(CloseStep::ReturnSegment(segment.pool()));
                }
                state.phase = Phase::Vacant;
                return Ok(CloseStep::Retired);
            }
            state.closing_at += 1;
            Ok(CloseStep::Pending)
        })??;
        let release = match pending {
            CloseStep::Pending => return Ok(CloseProgress::Pending),
            CloseStep::Retired => return Ok(CloseProgress::Retired),
            CloseStep::ReturnSegment(pool) => return reference.return_segment(pool, mode),
            CloseStep::Release(release) => release,
        };
        let mut work = TurnWorkspace::<3>::new();
        let mut pins = [const { None }; 1];
        let mut plan = work.plan_with_pins(&mut pins);
        release.plan(&mut plan)?;
        let handle = release.handle;
        plan.acquire(mode, |held| {
            let state = reference.locked(held)?;
            if state.closing_at != state.receive_capacity() + handle.slot
                || state.handle(handle)?.is_vacant()
            {
                return Ok(CloseProgress::Pending);
            }
            release.settle(held, None)?;
            reference.locked(held)?.closing_at += 1;
            Ok(CloseProgress::Pending)
        })?
    }
}

enum CloseStep {
    Pending,
    Release(HandleRelease),
    ReturnSegment(&'static Pool<'static, Segment>),
    Retired,
}
