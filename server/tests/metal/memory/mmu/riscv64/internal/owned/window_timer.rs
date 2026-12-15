//! Expose confirmed native timer stops to the running User witness.

use metal::{
    chrono::treaty::{Clock, Deadline},
    interrupt::treaty::{
        AbsoluteTimer, ReminderProgress, StopTimer, TimerEffect, TimerReceipt,
        reception::timer::UserTimer,
    },
    processor::treaty::Interrupt,
};
use metal_riscv64::interrupt::timer::{Failure, State, Timer};

pub(super) struct WindowTimer(pub(super) Timer<'static>, pub(super) fn());

impl WindowTimer {
    fn drain(&mut self, mut result: Result<(), Failure>) -> Result<(), Failure> {
        // The compare write has completed. Only the local pending bit may
        // still be draining. Never repeat the write or retry another error.
        for _ in 0..16 {
            if result != Err(Failure::Busy) || !matches!(self.0.state(), State::AwaitingClear(_)) {
                break;
            }
            result = self.0.confirm_effect();
        }
        result
    }
}

// SAFETY: The wrapper owns the original admitted Sstc comparator throughout
// the lease. Every operation and retained effect stays with that comparator.
unsafe impl AbsoluteTimer for WindowTimer {
    type Failure = Failure;

    fn arm_at(&mut self, target: Deadline<'_>) -> Result<(), Failure> {
        self.0.arm_at(target)
    }

    fn advance_deadline(&mut self, target: Deadline<'_>) -> Result<(), Failure> {
        self.0.advance_deadline(target)
    }

    fn confirmed_deadline(&self) -> Result<Option<Deadline<'_>>, Failure> {
        self.0.confirmed_deadline()
    }

    fn due(&self) -> Result<bool, Failure> {
        self.0.due()
    }

    fn pending_effect(&self) -> Result<Option<TimerEffect>, Failure> {
        self.0.pending_effect()
    }

    fn confirm_effect(&mut self) -> Result<(), Failure> {
        self.0.confirm_effect()
    }

    unsafe fn clear(&mut self) -> Result<(), Failure> {
        let result = unsafe { self.0.clear() };
        self.drain(result)
    }

    unsafe fn stop_due(&mut self) -> Result<(), Failure> {
        // Runtime calls stop_due only for a matching, pending User timer
        // capture. A clear on ECALL, software or external entry cannot tick.
        let result = unsafe { self.0.stop_due() };
        self.drain(result)?;
        (self.1)();
        Ok(())
    }
}

impl StopTimer for WindowTimer {
    fn clock(&self) -> &Clock {
        self.0.clock()
    }

    fn coverage(&mut self) -> Result<Deadline<'_>, Failure> {
        self.0.coverage()
    }

    unsafe fn accept_interrupt<'frame>(
        &mut self,
        interrupt: Interrupt<'frame>,
    ) -> Result<Option<TimerReceipt<'frame>>, Failure> {
        unsafe { self.0.accept_interrupt(interrupt) }
    }

    unsafe fn settle_idle(&mut self) -> Result<ReminderProgress, Failure> {
        unsafe { self.0.settle_idle() }
    }
}

// SAFETY: The source clock, idle state and pending line all come directly
// from the same native owner. The callback has no access to that owner.
unsafe impl UserTimer<'static> for WindowTimer {
    fn source_clock(&self) -> &'static Clock {
        UserTimer::source_clock(&self.0)
    }

    fn idle(&self) -> bool {
        self.0.idle()
    }

    fn pending(&self) -> Result<bool, Failure> {
        self.0.pending()
    }
}
