//! Native Unit material and its exact continuation settlement.

use {
    crate::basis::sign::{TockId, WaitResult},
    metal::processor::treaty::Continuation,
};

mod call;
pub(crate) use call::{CallResult, RETURN_WORDS};
mod exit;
pub mod fault;
mod stack;

pub use stack::Stacks;
pub(crate) use stack::{FundedWaitOutcome, FundedWaitReply};

use super::{
    End, Error, Execution, KernelBinding, Origin, Phase, Pool, PoolState, Record, UnitId,
    pool::Reservation,
};
use stack::{StackLease, StackPool};

/// Actual material owned by a live native Unit, including the outstanding
/// resume obligation after withdrawal or a completed wait.
pub struct Resident {
    stack: StackLease,
    resume: Option<Resume>,
    exit: [Option<exit::Intent>; exit::POSITIONS],
}

enum Resume {
    Stack,
    Observed(TockId, WaitResult),
}

// A stored observation must be consumed before another return can
// occupy this stack. Wait and Call retain their own refusal contracts.
fn accepts_result(slot: &Option<Resume>) -> bool {
    matches!(slot, None | Some(Resume::Stack))
}

/// Concrete native storage: its record owns a real continuation lease.
pub type UnitRecord<Binding> = Record<Binding, Resident>;
pub type KernelPool<Binding> = Pool<Binding, Resident, StackPool>;
pub(crate) type Units<Binding> = PoolState<Binding, Resident, StackPool>;
pub(crate) type UnitReservation = Reservation<Resident>;

impl<Binding: 'static> Units<Binding> {
    pub(crate) fn new<const N: usize>(
        stacks: &'static mut Stacks<N>,
        records: &'static mut [UnitRecord<Binding>],
        start: extern "C" fn(*const ()) -> !,
    ) -> Self {
        Self::initialize(StackPool::new(stacks, start), records)
    }

    pub(crate) fn reserve_in(
        &mut self,
        deck: Option<crate::basis::nest::DeckId>,
    ) -> Result<UnitReservation, Error> {
        self.reserve_with(|supply| {
            let stack = supply.claim(deck)?;
            Ok(Resident {
                stack,
                resume: None,
                exit: [const { None }; exit::POSITIONS],
            })
        })
    }

    pub(crate) fn cancel_reserved(&mut self, reservation: UnitReservation) {
        // No published admission can have used the private continuation.
        self.cancel_with(reservation, |supply, material| unsafe {
            supply.release(material.stack);
        });
    }

    pub(crate) fn publish(
        &mut self,
        id: UnitId,
        binding: Binding,
        origin: Origin,
    ) -> Result<(), (Binding, Error)> {
        if let Err(error) = self.check_origin(origin) {
            return Err((binding, error));
        }
        let reservation = match self.reserve_in(None) {
            Ok(reservation) => reservation,
            Err(error) => return Err((binding, error)),
        };
        assert_eq!(reservation.id(), id);
        self.commit_reserved(reservation, binding, origin);
        Ok(())
    }

    /// The funded gate must use the continuation and reply word of
    /// the same original live Unit. Both belong to its one stack lease.
    pub(crate) fn funded_entry(
        &mut self,
        id: UnitId,
    ) -> Result<(&Binding, &'static Continuation, &'static FundedWaitReply), Error> {
        let (binding, material) = self.unit(id)?.living()?;
        Ok((
            binding,
            material.stack.context(),
            material.stack.funded_wait_reply(),
        ))
    }

    /// Complete only the checked live Unit's original funded departure.
    /// The caller retains its Unit and Room Turns through the commit.
    pub(crate) fn complete_funded_wait(&mut self, id: UnitId, outcome: FundedWaitOutcome) {
        let (_, material) = self
            .unit(id)
            .and_then(|unit| unit.living())
            .expect("validated live Unit");
        material.stack.funded_wait_reply().publish(outcome);
    }

    pub(crate) fn stack_range(&mut self, id: UnitId) -> Result<core::ops::Range<usize>, Error> {
        match &self.unit(id)?.execution {
            Execution::Held { material, .. } => Ok(material.stack.range()),
            Execution::Released(_) => Err(Error::NotLive),
        }
    }

    pub(crate) fn live(&mut self, id: UnitId) -> Result<(&Binding, &'static Continuation), Error> {
        let (binding, material) = self.unit(id)?.living()?;
        Ok((binding, material.stack.context()))
    }

    fn resume(&mut self, id: UnitId) -> Result<&mut Option<Resume>, Error> {
        let (_, material) = self.unit(id)?.living()?;
        Ok(&mut material.resume)
    }

    pub(crate) fn retain_stack(&mut self, id: UnitId) -> Result<(), Error> {
        self.resume(id)?.get_or_insert(Resume::Stack);
        Ok(())
    }

    /// A retained stack or an undelivered wait result belongs to this Unit
    /// across withdrawal and any subsequent admission.
    pub(crate) fn has_continuation(&mut self, id: UnitId) -> Result<bool, Error> {
        Ok(
            matches!(&self.unit(id)?.execution, Execution::Held { material, phase: Phase::Living, .. } if material.resume.is_some()),
        )
    }

    pub(crate) fn check_wait_result_slot(&mut self, id: UnitId) -> Result<(), Error> {
        if accepts_result(self.resume(id)?) {
            Ok(())
        } else {
            Err(Error::WaitResult)
        }
    }

    /// Borrow the original slot through Room settlement. Ending still
    /// discharges the Park but has no recipient. Dropping a prepared
    /// write on a rejected settlement leaves the slot unchanged.
    pub(crate) fn wait_recipient(
        &mut self,
        id: UnitId,
    ) -> Result<Option<impl FnOnce(TockId, WaitResult) + '_>, Error> {
        let slot = match &mut self.unit(id)?.execution {
            Execution::Held {
                phase: Phase::Living,
                material,
                ..
            } => &mut material.resume,
            Execution::Held {
                phase: Phase::Ending(_),
                ..
            } => return Ok(None),
            Execution::Released(_) => return Err(Error::Gone),
        };
        if !accepts_result(slot) {
            return Err(Error::WaitResult);
        }
        Ok(Some(move |wait, outcome| {
            *slot = Some(Resume::Observed(wait, outcome));
        }))
    }

    pub(crate) fn take_wait_result(
        &mut self,
        id: UnitId,
        wait: TockId,
    ) -> Result<WaitResult, Error> {
        let resume = self.resume(id)?;
        match *resume {
            Some(Resume::Observed(original, outcome)) if original == wait => {
                *resume = Some(Resume::Stack);
                Ok(outcome)
            }
            _ => Err(Error::WaitResult),
        }
    }
}

impl<Entry: 'static, Native: 'static> Units<KernelBinding<Entry, Native>> {
    /// # Safety
    ///
    /// The caller holds the protection proving Room released the admission
    /// and Metal no longer holds any use of this exact continuation.
    pub(crate) unsafe fn finish_end(
        &mut self,
        id: UnitId,
    ) -> Result<Option<super::binding::Release>, Error> {
        self.finish_with(id, |supply, material| unsafe {
            assert!(
                material.exit.iter().all(Option::is_none),
                "ExitIntent has not handed off"
            );
            supply.release(material.stack);
        })
        .map(|binding| binding.map(KernelBinding::into_release))
    }

    /// A cancellation selected while this trusted cooperative entry still
    /// owns its stack. Only its contracted cutpoint can make the real leave.
    pub(crate) fn stopping_stack(
        &mut self,
        unit: UnitId,
    ) -> Result<Option<&'static Continuation>, Error> {
        match &self.unit(unit)?.execution {
            Execution::Held {
                phase: Phase::Ending(End::Cancelled),
                binding,
                material,
            } if binding.stoppable => Ok(Some(material.stack.context())),
            _ => Ok(None),
        }
    }
}

/// Only this continuation can couple Call or Exit to a Unit write.
pub(in crate::basis) struct LeaveSeal(());
#[cfg(test)]
pub(in crate::basis) const TEST_SEAL: LeaveSeal = LeaveSeal(());
