//! Native Unit material and its exact continuation settlement.

use {
    crate::basis::sign::{TockId, WaitResult},
    metal::processor::treaty::Continuation,
};

#[cfg(limen_target)]
mod call;
#[cfg(limen_target)]
pub(crate) use call::{CallResult, RETURN_WORDS};
mod exit;
pub mod fault;
mod stack;

pub use stack::Stacks;
pub(crate) use stack::{FundedWaitOutcome, FundedWaitReply};

use super::{
    End, Error, KernelBinding, Origin, Pool, Record, Records, State, UnitId, pool::Reservation,
};
use stack::{StackLease, StackPool};

/// The live or ending Unit owns these two pieces as one execution.
pub(super) struct Execution<Binding, Material> {
    pub(super) binding: Binding,
    pub(super) material: Material,
}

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

pub(crate) enum WaitDestination<'a> {
    Receive(WaitRecipient<'a>),
    SettleOnly,
}

/// The original living Unit's result location, protected until publication.
pub(crate) struct WaitRecipient<'a>(&'a mut Option<Resume>);

impl<'a> WaitRecipient<'a> {
    fn check(slot: &'a mut Option<Resume>) -> Result<Self, Error> {
        if !matches!(slot, None | Some(Resume::Stack)) {
            return Err(Error::WaitResult);
        }
        Ok(Self(slot))
    }

    pub(crate) fn publish(self, wait: TockId, outcome: WaitResult) {
        *self.0 = Some(Resume::Observed(wait, outcome));
    }
}

/// Concrete native storage: its record owns a real continuation lease.
pub type UnitRecord<Binding> = Record<Binding, Resident>;
pub type KernelPool<Binding> = Pool<Binding, Resident, StackPool>;
pub(crate) type Units<Binding> = Records<Binding, Resident, StackPool>;
pub(crate) type UnitReservation = Reservation<Resident>;

impl<Binding: 'static> Units<Binding> {
    #[cfg_attr(
        not(limen_target),
        expect(
            dead_code,
            reason = "the kernel major establishes the resident stack and record supplies"
        )
    )]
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
        assert_eq!(reservation.id, id);
        self.commit_reserved(reservation, binding, origin);
        Ok(())
    }

    /// One preallocated reply word accompanies this Unit's exclusive stack.
    /// Only its own funded departure writes it, before that Unit can resume.
    pub(crate) fn funded_wait_reply(
        &mut self,
        id: UnitId,
    ) -> Result<&'static FundedWaitReply, Error> {
        match &self.record(id)?.state {
            State::Living(bound) => Ok(bound.material.stack.funded_wait_reply()),
            _ => Err(Error::NotLive),
        }
    }

    /// Complete only the checked live Unit's original funded departure.
    /// The caller retains its Unit and Room Turns through the commit.
    pub(crate) fn complete_funded_wait(&mut self, id: UnitId, outcome: FundedWaitOutcome) {
        self.funded_wait_reply(id)
            .expect("validated live Unit")
            .publish(outcome);
    }

    pub(crate) fn stack_range(&mut self, id: UnitId) -> Result<core::ops::Range<usize>, Error> {
        match &self.record(id)?.state {
            State::Living(bound)
            | State::Ending {
                execution: bound, ..
            } => Ok(bound.material.stack.range()),
            _ => Err(Error::NotLive),
        }
    }

    pub(crate) fn live(&mut self, id: UnitId) -> Result<(&Binding, &'static Continuation), Error> {
        match &mut self.record(id)?.state {
            State::Living(bound) => Ok((&bound.binding, bound.material.stack.context())),
            _ => Err(Error::NotLive),
        }
    }

    fn resume(&mut self, id: UnitId) -> Result<&mut Option<Resume>, Error> {
        match &mut self.record(id)?.state {
            State::Living(bound) => Ok(&mut bound.material.resume),
            _ => Err(Error::NotLive),
        }
    }

    pub(crate) fn retain_stack(&mut self, id: UnitId) -> Result<(), Error> {
        self.resume(id)?.get_or_insert(Resume::Stack);
        Ok(())
    }

    /// A retained stack or an undelivered wait result belongs to this Unit
    /// across withdrawal and any subsequent admission.
    pub(crate) fn has_continuation(&mut self, id: UnitId) -> Result<bool, Error> {
        Ok(
            matches!(&self.record(id)?.state, State::Living(bound) if bound.material.resume.is_some()),
        )
    }

    pub(crate) fn check_wait_result_slot(&mut self, id: UnitId) -> Result<(), Error> {
        WaitRecipient::check(self.resume(id)?).map(|_| ())
    }

    pub(crate) fn wait_destination(&mut self, id: UnitId) -> Result<WaitDestination<'_>, Error> {
        match &mut self.record(id)?.state {
            State::Living(bound) => {
                WaitRecipient::check(&mut bound.material.resume).map(WaitDestination::Receive)
            }
            State::Ending { .. } => Ok(WaitDestination::SettleOnly),
            _ => Err(Error::Gone),
        }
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
            assert!(
                material.exit.iter().all(Option::is_none),
                "ExitIntent has not handed off"
            );
            supply.release(material.stack);
        })
    }
}

impl<Entry: 'static, Native: 'static> Units<KernelBinding<Entry, Native>> {
    /// A cancellation selected while this trusted cooperative entry still
    /// owns its stack. Only its contracted cutpoint can make the real leave.
    pub(crate) fn stopping_stack(
        &mut self,
        unit: UnitId,
    ) -> Result<Option<&'static Continuation>, Error> {
        match &self.record(unit)?.state {
            State::Ending {
                end: End::Cancelled,
                execution,
            } if execution.binding.stoppable => Ok(Some(execution.material.stack.context())),
            _ => Ok(None),
        }
    }
}
