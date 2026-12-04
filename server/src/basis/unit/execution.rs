//! Native Unit material and its exact continuation settlement.

use crate::{
    basis::sign::{TockId, WaitResult},
    metal::processor::treaty::Continuation,
};

use super::{
    Error, KernelBinding, Origin, State, UnitId,
    record::{Pool, Record, Records, Reservation},
    stack::{StackLease, StackPool, Stacks},
};

/// Actual material owned by a live native Unit, including the outstanding
/// resume obligation after withdrawal or a completed wait.
pub struct Resident {
    pub(super) stack: StackLease,
    resume: Option<Resume>,
}

enum Resume {
    Stack,
    Observed(TockId, WaitResult),
}

/// Concrete native storage: its record owns a real continuation lease.
pub type UnitRecord<Binding> = Record<Binding, Resident>;
pub type KernelPool<Binding> = Pool<Binding, Resident, StackPool>;
pub(crate) type Units<Binding> = Records<Binding, Resident, StackPool>;
pub(crate) type UnitReservation = Reservation<Resident>;

impl<Binding: 'static> Units<Binding> {
    pub(crate) fn new<const N: usize>(
        stacks: &'static mut Stacks<N>,
        records: &'static mut [UnitRecord<Binding>],
    ) -> Self {
        Self::initialize(StackPool::new(stacks), records)
    }

    pub(crate) fn reserve(
        &mut self,
        start: extern "C" fn(*const ()) -> !,
    ) -> Result<UnitReservation, Error> {
        self.reserve_with(|supply| {
            let stack = supply.claim(start).ok_or(Error::Capacity)?;
            Ok(Resident {
                stack,
                resume: None,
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
        start: extern "C" fn(*const ()) -> !,
    ) -> Result<(), (Binding, Error)> {
        if let Err(error) = self.check_origin(origin) {
            return Err((binding, error));
        }
        let reservation = match self.reserve(start) {
            Ok(reservation) => reservation,
            Err(error) => return Err((binding, error)),
        };
        assert_eq!(reservation.id, id);
        self.commit_reserved(reservation, binding, origin);
        Ok(())
    }

    #[cfg(target_arch = "riscv64")]
    pub(crate) fn ending_binding_mut(&mut self, id: UnitId) -> Result<&mut Binding, Error> {
        match &mut self.record(id)?.state {
            State::Ending { binding, .. } => Ok(&mut binding.binding),
            _ => Err(Error::NotEnding),
        }
    }
    #[cfg(target_arch = "riscv64")]
    pub(crate) fn live_binding_mut(&mut self, id: UnitId) -> Result<&mut Binding, Error> {
        match &mut self.record(id)?.state {
            State::Live(bound) => Ok(&mut bound.binding),
            _ => Err(Error::NotLive),
        }
    }
    /// One preallocated reply word accompanies this Unit's exclusive stack.
    /// Only its own funded departure writes it, before that Unit can resume.
    pub(crate) fn funded_wait_reply(
        &mut self,
        id: UnitId,
    ) -> Result<&'static core::sync::atomic::AtomicBool, Error> {
        match &self.record(id)?.state {
            State::Live(bound) => Ok(bound.material.stack.funded_wait_reply()),
            _ => Err(Error::NotLive),
        }
    }

    pub(crate) fn stack_range(&mut self, id: UnitId) -> Result<core::ops::Range<usize>, Error> {
        match &self.record(id)?.state {
            State::Live(bound) | State::Ending { binding: bound, .. } => {
                Ok(bound.material.stack.range())
            }
            _ => Err(Error::NotLive),
        }
    }

    pub(crate) fn live(&mut self, id: UnitId) -> Result<(&Binding, &'static Continuation), Error> {
        match &mut self.record(id)?.state {
            State::Live(bound) => Ok((&bound.binding, bound.material.stack.context())),
            _ => Err(Error::NotLive),
        }
    }

    fn resume(&mut self, id: UnitId) -> Result<&mut Option<Resume>, Error> {
        match &mut self.record(id)?.state {
            State::Live(bound) => Ok(&mut bound.material.resume),
            _ => Err(Error::NotLive),
        }
    }

    pub(crate) fn retain_stack(&mut self, id: UnitId) -> Result<(), Error> {
        self.resume(id)?.get_or_insert(Resume::Stack);
        Ok(())
    }

    pub(crate) fn check_wait_result_slot(&mut self, id: UnitId) -> Result<(), Error> {
        if matches!(self.resume(id)?, Some(Resume::Observed(..))) {
            return Err(Error::WaitResult);
        }
        Ok(())
    }

    /// The settlement owner checked the live destination and its empty result
    /// slot under this same Turn before committing the Room transition.
    pub(crate) fn set_observed_result(&mut self, id: UnitId, wait: TockId, outcome: WaitResult) {
        let resume = self.resume(id).expect("validated live continuation");
        assert!(!matches!(resume, Some(Resume::Observed(..))));
        *resume = Some(Resume::Observed(wait, outcome));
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

    /// # Safety
    ///
    /// The caller holds the protection proving Room released the admission
    /// and Metal no longer holds any use of this exact continuation.
    pub(crate) unsafe fn finish_end(&mut self, id: UnitId) -> Result<Option<Binding>, Error> {
        self.finish_with(id, |supply, material| unsafe {
            supply.release(material.stack);
        })
    }
}

impl<Entry: 'static, Native: 'static> Units<KernelBinding<Entry, Native>> {
    /// A withdrawn or delivered cooperative continuation must resume unless
    /// its entry certifies terminal cleanup at this cutpoint.
    pub(crate) fn requires_resume(&mut self, id: UnitId) -> Result<bool, Error> {
        Ok(matches!(&self.record(id)?.state, State::Live(bound)
            if bound.material.resume.is_some() && !bound.binding.stoppable))
    }
}
