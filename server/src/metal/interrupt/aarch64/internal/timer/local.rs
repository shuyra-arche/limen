//! The original virtual comparator and its exclusively borrowed receiver.

use core::time::Duration;

use super::{Failure, ReceptionFailure, State, VirtualTimer};
use crate::metal::{
    chrono::treaty::{Clock, Deadline},
    interrupt::{
        aarch64::gic::{
            cpu_interface::CpuInterface,
            reception::{Failure as GicFailure, State as Reception},
        },
        treaty::{
            AbsoluteTimer, ReminderProgress, StopTimer, TimerEffect, TimerReceipt, absolute::Sealed,
        },
    },
    processor::treaty::Interrupt,
};

/// Retain both original owners across programming, actual reception and
/// preparation of the same PPI for the next comparison.
#[must_use]
pub struct LocalTimer<'scope, 'tree, 'map> {
    timer: VirtualTimer<'scope, 'tree, 'map>,
    receiver: &'scope mut CpuInterface<'map>,
}

impl<'scope, 'tree, 'map> LocalTimer<'scope, 'tree, 'map> {
    /// Pair the already admitted comparator with the actual local receiver.
    /// Failure returns both owners and their original native effects.
    pub fn bind(
        mut timer: VirtualTimer<'scope, 'tree, 'map>,
        receiver: &'scope mut CpuInterface<'map>,
    ) -> Result<
        Self,
        (
            VirtualTimer<'scope, 'tree, 'map>,
            &'scope mut CpuInterface<'map>,
            ReceptionFailure,
        ),
    > {
        if let Err(error) = timer.prepare(receiver) {
            return Err((timer, receiver, error));
        }
        Ok(Self { timer, receiver })
    }

    /// Observe the actual comparator's pending level before IAR.
    pub fn pending(&self) -> Result<bool, ReceptionFailure> {
        self.timer.pending().map_err(ReceptionFailure::Comparator)
    }

    /// Renew this comparator after its original IRQ completed and the
    /// interrupted Unit could not yet hand off to its dispatcher.
    pub fn retry_interrupt(
        &mut self,
        receipt: &TimerReceipt<'_>,
        delay: Duration,
        next_wait: Option<Deadline<'_>>,
    ) -> Result<(), ReceptionFailure> {
        self.timer
            .retry_interrupt(self.receiver, receipt, delay, next_wait)
    }

    fn received(&self) -> Result<(), ReceptionFailure> {
        self.receiver
            .destination()
            .map_err(ReceptionFailure::Receiver)?;
        if self.receiver.state() != Reception::Empty {
            return Err(ReceptionFailure::Receiver(GicFailure::Busy));
        }
        Ok(())
    }
}

impl Sealed for LocalTimer<'_, '_, '_> {}

impl AbsoluteTimer for LocalTimer<'_, '_, '_> {
    type Failure = ReceptionFailure;

    fn arm_at(&mut self, target: Deadline<'_>) -> Result<(), Self::Failure> {
        self.timer.prepare(self.receiver)?;
        self.timer
            .arm_at(target)
            .map_err(ReceptionFailure::Comparator)
    }

    fn advance_deadline(&mut self, target: Deadline<'_>) -> Result<(), Self::Failure> {
        self.timer.verify_receiver(self.receiver)?;
        self.timer
            .advance_deadline(target)
            .map_err(ReceptionFailure::Comparator)
    }

    fn confirmed_deadline(&self) -> Result<Option<Deadline<'_>>, Self::Failure> {
        self.received()?;
        self.timer
            .confirmed_deadline()
            .map_err(ReceptionFailure::Comparator)
    }

    fn due(&self) -> Result<bool, Self::Failure> {
        self.received()?;
        self.timer.due().map_err(ReceptionFailure::Comparator)
    }

    fn pending_effect(&self) -> Result<Option<TimerEffect>, Self::Failure> {
        let effect = self
            .timer
            .pending_effect()
            .map_err(ReceptionFailure::Comparator)?;
        if self.receiver.state() != Reception::Empty {
            if matches!(self.timer.state(), State::Idle | State::Masking(_)) {
                return Ok(Some(TimerEffect::Clearing));
            }
            return Err(ReceptionFailure::Receiver(GicFailure::Busy));
        }
        Ok(effect)
    }

    fn confirm_effect(&mut self) -> Result<(), Self::Failure> {
        let effect = self
            .pending_effect()?
            .ok_or(ReceptionFailure::Comparator(Failure::Busy))?;
        if self
            .timer
            .pending_effect()
            .map_err(ReceptionFailure::Comparator)?
            .is_some()
        {
            self.timer
                .confirm_effect()
                .map_err(ReceptionFailure::Comparator)?;
        }
        if effect == TimerEffect::Clearing
            && let Some(stopped) = self.timer.stopped_ppi()
        {
            let mut claim = self
                .receiver
                .claim()
                .ok_or(ReceptionFailure::Receiver(GicFailure::Busy))?;
            claim
                .complete_ppi(stopped)
                .map_err(ReceptionFailure::Receiver)?;
        }
        self.received()
    }

    unsafe fn clear(&mut self) -> Result<(), Self::Failure> {
        if self.confirmed_deadline()?.is_some() {
            // This owner cannot discard a live level/PPI obligation.
            return Err(ReceptionFailure::Comparator(Failure::Busy));
        }
        unsafe { self.timer.clear() }.map_err(ReceptionFailure::Comparator)
    }

    unsafe fn stop_due(&mut self) -> Result<(), Self::Failure> {
        // A due level still requires the actual native reception.
        Err(ReceptionFailure::Comparator(Failure::Busy))
    }
}

impl StopTimer for LocalTimer<'_, '_, '_> {
    fn clock(&self) -> &Clock {
        self.timer.clock()
    }

    fn coverage(&mut self) -> Result<Deadline<'_>, Self::Failure> {
        self.timer.verify_receiver(self.receiver)?;
        self.timer.coverage().map_err(ReceptionFailure::Comparator)
    }

    unsafe fn accept_interrupt<'frame>(
        &mut self,
        interrupt: Interrupt<'frame>,
    ) -> Result<Option<TimerReceipt<'frame>>, Self::Failure> {
        unsafe { self.timer.accept_interrupt(self.receiver, interrupt) }.map(Some)
    }

    unsafe fn settle_idle(&mut self) -> Result<ReminderProgress, Self::Failure> {
        if self.confirmed_deadline()?.is_none() {
            return Ok(ReminderProgress::Idle);
        }
        Ok(if self.due()? {
            ReminderProgress::AwaitInterrupt
        } else {
            ReminderProgress::Armed
        })
    }
}
