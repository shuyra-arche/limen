//! Retire exact grants and return the original snapshot material.

use crate::{
    basis::{
        flat::{Phase, snapshot::Snapshot},
        pend::{self},
    },
    metal::{
        memory::allocator::treaty::Retired,
        sync::treaty::{TurnMode, TurnWorkspace},
    },
};

use crate::basis::copy::Error;

use super::{PayloadRef, PayloadSlot, State};

impl PayloadSlot {
    /// Advance one original retirement. Any returned physical token belongs
    /// in the caller's independent source return position.
    ///
    /// # Safety
    /// The caller provides durable return storage and preserves the original
    /// physical address relationship until that return is accepted.
    pub unsafe fn advance_retirement(
        &'static self,
        returned: &mut Option<Retired>,
        mode: TurnMode,
    ) -> Result<crate::basis::copy::CloseProgress, Error> {
        let selected = self.state.acquire(|state| match *state {
            State::Vacant => Ok(None),
            State::Queued(..) => Err(Error::Busy),
            State::Delivered(original, ..) | State::Retiring(original, _) => Ok(Some(original)),
        })??;
        let Some(original) = selected else {
            return Ok(crate::basis::copy::CloseProgress::Retired);
        };
        let snapshot = original.advance_grants(mode)?;
        let Some(snapshot) = snapshot else {
            return Ok(crate::basis::copy::CloseProgress::Pending);
        };
        let flat = snapshot.flat();
        match flat.phase()? {
            Phase::Living => flat.begin_delete(snapshot.delete, mode)?,
            Phase::Retiring => {
                let receiver = snapshot.delete.receiver();
                if let Some(cell) = receiver.observe()? {
                    unsafe { receiver.retire(cell, returned, mode) }?;
                } else {
                    flat.advance_retirement(snapshot.delete, mode)?;
                }
            }
            Phase::Retired => {
                let receipt = snapshot.delete.receipt()?.ok_or(Error::Conflict)?;
                let mut work = TurnWorkspace::<4>::new();
                let mut plan = work.plan();
                original.plan(&mut plan);
                snapshot.cell.slot().plan(&mut plan);
                snapshot.delete.plan_acknowledgement(&mut plan);
                plan.acquire(mode, |held| {
                    if !matches!(*held.access(&self.state).expect("original Payload slot"), State::Retiring(found, _) if found == original) {
                        return Err(Error::Gone);
                    }
                    snapshot.delete.check_acknowledgement(held, receipt)?;
                    snapshot.cell.check_retired(held)?;
                    snapshot.delete.finish_acknowledgement(held);
                    *held.access(&self.state).expect("original Payload slot") = State::Vacant;
                    Ok::<_, Error>(())
                })??;
                return Ok(crate::basis::copy::CloseProgress::Retired);
            }
            Phase::Vacant => return Err(Error::Gone),
        }
        Ok(crate::basis::copy::CloseProgress::Pending)
    }
}

impl PayloadRef {
    // Settle one exact grant before the original physical retirement.
    // Actual Record return belongs to its typed Pool and may run later.
    #[inline(never)]
    fn advance_grants(self, mode: TurnMode) -> Result<Option<Snapshot>, Error> {
        let original = self.slot.state.acquire(|state| match *state {
            State::Delivered(found, _, grants) if found == self => {
                Ok(grants.select.or(grants.read))
            }
            State::Retiring(found, _) if found == self => Ok(None),
            _ => Err(Error::Gone),
        })??;
        let mut work = TurnWorkspace::<3>::new();
        let mut pins = [const { None }; 1];
        let mut plan = work.plan_with_pins(&mut pins);
        self.plan(&mut plan);
        let pending = match original {
            Some(branch) => match branch.plan_root_retirement(&mut plan) {
                Ok(()) => true,
                // The exact old private root can already have been returned
                // by its independent supplier, never by a new publication.
                Err(pend::Error::Receiver) => false,
                Err(error) => return Err(error.into()),
            },
            None => false,
        };
        plan.acquire(mode, |held| {
            let state = *held
                .access(&self.slot.state)
                .expect("original Payload slot");
            match state {
                State::Delivered(found, snapshot, mut grants) if found == self => {
                    if grants.select.or(grants.read) != original {
                        return Ok(None);
                    }
                    let branch = original.ok_or(Error::Conflict)?;
                    if pending {
                        match branch.detach_empty_root(held) {
                            Ok(()) => {}
                            Err(pend::Error::References | pend::Error::Installed) => {
                                return Ok(None);
                            }
                            Err(error) => return Err(error.into()),
                        }
                    }
                    let next = if grants.select.is_some() {
                        grants.select = None;
                        State::Delivered(self, snapshot, grants)
                    } else {
                        State::Retiring(self, snapshot)
                    };
                    *held
                        .access(&self.slot.state)
                        .expect("original Payload slot") = next;
                    Ok(None)
                }
                State::Retiring(found, snapshot) if found == self => Ok(Some(snapshot)),
                _ => Err(Error::Gone),
            }
        })?
    }
}
