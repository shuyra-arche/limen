//! Bind one actual StopTimer for resident consumers without propagating
//! its concrete type or discarding its original native failures.

use super::{AbsoluteTimer, ReminderProgress, StopTimer, TimerEffect, TimerReceipt};
use crate::{
    chrono::treaty::{Clock, Deadline},
    interrupt::riscv64::internal::timer::Failure,
    processor::treaty::Interrupt,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApicFailure {
    Scope,
    Busy,
    Unconfirmed,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GicFailure {
    Scope,
    Busy,
    Exhausted,
    Special(u32),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ComparatorFailure {
    Scope,
    Busy,
    Range,
    Unconfirmed,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReceptionFailure {
    Comparator(ComparatorFailure),
    Receiver(GicFailure),
    Empty,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StopFailure {
    Riscv(Failure),
    Arm(ReceptionFailure),
    X86(ApicFailure),
}

impl From<Failure> for StopFailure {
    fn from(error: Failure) -> Self {
        Self::Riscv(error)
    }
}

impl From<ReceptionFailure> for StopFailure {
    fn from(error: ReceptionFailure) -> Self {
        Self::Arm(error)
    }
}

impl From<ApicFailure> for StopFailure {
    fn from(error: ApicFailure) -> Self {
        Self::X86(error)
    }
}

/// The original exclusive native owner in caller-supplied resident storage.
/// Construction requires the original owner implementing the StopTimer contract.
/// The common consumer borrows this owner; no allocation, copied control
/// authority, synthetic backend or global registry is required.
#[must_use]
pub struct StopSource<T: StopTimer> {
    timer: T,
}

impl<T: StopTimer> StopSource<T> {
    pub fn new(timer: T) -> Self {
        Self { timer }
    }
}

unsafe impl<T: StopTimer> AbsoluteTimer for StopSource<T>
where
    T::Failure: Into<StopFailure>,
{
    type Failure = StopFailure;

    fn arm_at(&mut self, target: Deadline<'_>) -> Result<(), StopFailure> {
        self.timer.arm_at(target).map_err(Into::into)
    }

    fn advance_deadline(&mut self, target: Deadline<'_>) -> Result<(), StopFailure> {
        self.timer.advance_deadline(target).map_err(Into::into)
    }

    fn confirmed_deadline(&self) -> Result<Option<Deadline<'_>>, StopFailure> {
        self.timer.confirmed_deadline().map_err(Into::into)
    }

    fn due(&self) -> Result<bool, StopFailure> {
        self.timer.due().map_err(Into::into)
    }

    fn pending_effect(&self) -> Result<Option<TimerEffect>, StopFailure> {
        self.timer.pending_effect().map_err(Into::into)
    }

    fn confirm_effect(&mut self) -> Result<(), StopFailure> {
        self.timer.confirm_effect().map_err(Into::into)
    }

    unsafe fn clear(&mut self) -> Result<(), StopFailure> {
        unsafe { self.timer.clear() }.map_err(Into::into)
    }

    unsafe fn stop_due(&mut self) -> Result<(), StopFailure> {
        unsafe { self.timer.stop_due() }.map_err(Into::into)
    }
}

impl<T: StopTimer> StopTimer for StopSource<T>
where
    T::Failure: Into<StopFailure>,
{
    fn clock(&self) -> &Clock {
        self.timer.clock()
    }

    fn coverage(&mut self) -> Result<Deadline<'_>, StopFailure> {
        self.timer.coverage().map_err(Into::into)
    }

    unsafe fn accept_interrupt<'frame>(
        &mut self,
        interrupt: Interrupt<'frame>,
    ) -> Result<Option<TimerReceipt<'frame>>, StopFailure> {
        unsafe { self.timer.accept_interrupt(interrupt) }.map_err(Into::into)
    }

    unsafe fn settle_idle(&mut self) -> Result<ReminderProgress, StopFailure> {
        unsafe { self.timer.settle_idle() }.map_err(Into::into)
    }
}
