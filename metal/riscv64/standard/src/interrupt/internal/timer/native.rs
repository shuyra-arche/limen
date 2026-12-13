use super::{ClearStep, Clearing, Effect, Event, Failure, Prior, ProgramStep, State};
use crate::chrono::counter::Counter;
use metal::firmware::treaty::sbi::TimerService;
use metal::interrupt::treaty::reception::timer::SstcRegisters;
use metal::{
    chrono::treaty::{Clock, Deadline},
    description::treaty::devicetree::Node,
    interrupt::{
        treaty::reception::supervisor::{Cause, Reception},
        treaty::{AbsoluteTimer, ReminderProgress, StopTimer, TimerEffect, TimerReceipt},
    },
    processor::{
        description::{
            cpu::Cpu,
            riscv64::isa::{RiscvExtension, RiscvIsa},
        },
        treaty::Interrupt,
    },
};

const OBSERVATIONS: usize = 1024;

#[derive(Clone, Copy)]
enum Comparator {
    Sstc(&'static SstcOperations),
    Sbi(TimerService),
}

/// The exact provider selected at this timer's Sstc admission. It can neither
/// be replaced nor used to obtain another reception line or comparator owner.
struct SstcOperations {
    comparison: unsafe fn() -> u64,
    set_comparison: unsafe fn(u64),
}

impl Comparator {
    fn read_comparison(self) -> Option<u64> {
        match self {
            Self::Sstc(operations) => Some(unsafe { (operations.comparison)() }),
            Self::Sbi(_) => None,
        }
    }

    fn set(self, count: u64) -> Result<(), Failure> {
        match self {
            Self::Sstc(operations) => {
                unsafe { (operations.set_comparison)(count) };
                (unsafe { (operations.comparison)() } == count)
                    .then_some(())
                    .ok_or(Failure::Unconfirmed)
            }
            Self::Sbi(service) => unsafe { service.set(count) }.map_err(Failure::Firmware),
        }
    }
}

/// One actual Hart's exclusive timer programming responsibility.
/// Not Send or Sync: calls never program another Hart's comparison register.
#[must_use]
pub struct Timer<'a> {
    counter: &'a Counter<'a>,
    local: &'a mut Reception,
    comparator: Comparator,
    state: State,
}

impl<'a> Timer<'a> {
    /// # Safety
    /// The actual Hart grants stimecmp and time access to this supervisor
    /// and delegates STIP. The original comparison and wake obligations
    /// have been settled or transferred. No other programmer may access
    /// the same comparator until this owner shuts successfully.
    /// R accesses that exact comparator in the counter's original time domain.
    /// Its operations remain fixed for this owner's complete lifetime.
    pub unsafe fn admit_sstc<R: SstcRegisters>(
        cpu: &Cpu<Node<'_, '_>>,
        isa: RiscvIsa<'_>,
        counter: &'a Counter<'a>,
        local: &'a mut Reception,
    ) -> Result<Self, Failure> {
        if !cpu.enabled()
            || cpu.node().id() != isa.source()
            || cpu.node().parent_id() != Some(counter.source())
            || counter.clock().processor() as u64 != cpu.id()
            || !isa.has(RiscvExtension::SupervisorTimer)
        {
            return Err(Failure::Scope);
        }
        Self::admit(
            counter,
            local,
            Comparator::Sstc(&SstcOperations {
                comparison: R::comparison,
                set_comparison: R::set_comparison,
            }),
        )
    }

    /// # Safety
    /// The actual SBI TIME service controls this Hart's comparator in the
    /// admitted time domain. Its original comparison and wake obligations
    /// have been settled or transferred. No other programmer may access
    /// the same comparator until this owner shuts successfully.
    pub unsafe fn admit_sbi(
        counter: &'a Counter<'a>,
        service: TimerService,
        local: &'a mut Reception,
    ) -> Result<Self, Failure> {
        Self::admit(counter, local, Comparator::Sbi(service))
    }

    fn admit(
        counter: &'a Counter<'a>,
        local: &'a mut Reception,
        comparator: Comparator,
    ) -> Result<Self, Failure> {
        if counter.clock().processor() as u64 != local.hart() || local.cause() != Cause::Timer {
            return Err(Failure::Scope);
        }
        if !local.valid() {
            return Err(Failure::Context);
        }
        if local.enabled() {
            return Err(Failure::Busy);
        }
        Ok(Self {
            counter,
            local,
            comparator,
            state: State::Inherited(comparator.read_comparison()),
        })
    }

    pub(crate) fn source_clock(&self) -> &'a Clock {
        self.counter.clock()
    }

    pub fn state(&self) -> State {
        self.state
    }

    fn context(&self) -> Result<(), Failure> {
        if !self.local.valid() || self.local.hart() != self.counter.clock().processor() as u64 {
            return Err(Failure::Context);
        }
        Ok(())
    }

    /// Actual counter in the admitted domain, not a time-domain conversion.
    pub fn counter(&self) -> Result<u64, Failure> {
        self.context()?;
        self.counter
            .clock()
            .sample()
            .map(|sample| sample.count())
            .ok_or(Failure::Context)
    }

    pub fn pending(&self) -> Result<bool, Failure> {
        self.context()?;
        Ok(self.local.pending())
    }

    /// Replace the current comparison without first masking it.
    ///
    /// # Safety
    /// This replacement preserves every committed stop and wake obligation.
    /// A later target requires independent evidence that earlier obligations
    /// have settled or another source still covers them.
    pub unsafe fn rearm(&mut self, deadline: Deadline<'_>) -> Result<(), Failure> {
        let target = self
            .counter
            .clock()
            .count_for(deadline)
            .ok_or(Failure::Scope)?;
        let now = self.counter()?;
        self.state.advance(Event::Rearm { now, target })?;
        self.drive()
    }

    /// Renew a declined ordinary scheduling interrupt on its original line.
    /// The accepted capture proves this processor independently of the
    /// ordinary dispatcher stack. Complete the prior clear before enabling
    /// the new comparison; an unconfirmed step stays in the timer record.
    pub fn retry_interrupt(
        &mut self,
        receipt: &TimerReceipt<'_>,
        delay: core::time::Duration,
        next_wait: Option<Deadline<'_>>,
    ) -> Result<(), Failure> {
        if receipt.interrupt().cause() != Cause::Timer
            || receipt.processor().get() as u64 != self.local.hart()
        {
            return Err(Failure::Context);
        }
        if matches!(self.state, State::Uncertain(Effect::Programming(_))) {
            return self.confirm_native_effect();
        }
        let clock = self.counter.clock();
        let now = clock
            .sample_on_interrupt(receipt.interrupt())
            .ok_or(Failure::Context)?
            .count();
        let target = receipt
            .retry_deadline(clock, delay, next_wait)
            .and_then(|deadline| clock.count_for(deadline))
            .ok_or(Failure::Scope)?;
        let program = self.state.prepare_retry(now, target)?;
        if self.local.enabled() {
            return Err(Failure::Unconfirmed);
        }
        self.confirm_native_effect()?;
        self.state = program;
        self.drive()
    }

    fn confirm_native_effect(&mut self) -> Result<(), Failure> {
        let event = match self.state {
            State::Uncertain(Effect::Programming(program)) => match program.step {
                ProgramStep::Compare => {
                    let observed = self.comparator.read_comparison();
                    Event::Compared(
                        (observed == Some(program.requested))
                            .then_some(())
                            .ok_or(Failure::Unconfirmed),
                    )
                }
                ProgramStep::Enable => Event::Enabled(self.local.enabled()),
            },
            State::Uncertain(Effect::Clearing(clear)) => match clear.step {
                ClearStep::Mask => Event::Masked(!self.local.enabled()),
                ClearStep::Compare => Event::Compared(
                    (self.comparator.read_comparison() == Some(u64::MAX))
                        .then_some(())
                        .ok_or(Failure::Unconfirmed),
                ),
            },
            State::Clearing(_) | State::AwaitingClear(_) => return self.drive(),
            _ => return Err(Failure::Busy),
        };
        self.state.advance(event)?;
        self.drive()
    }

    fn drive(&mut self) -> Result<(), Failure> {
        loop {
            let event = match self.state {
                State::Programming(program) => match program.step {
                    ProgramStep::Compare => Event::Compared(self.comparator.set(program.requested)),
                    ProgramStep::Enable => {
                        unsafe { self.local.set(true) };
                        Event::Enabled(self.local.enabled())
                    }
                },
                State::Clearing(clear) => match clear.step {
                    ClearStep::Mask => {
                        unsafe { self.local.set(false) };
                        Event::Masked(!self.local.enabled())
                    }
                    ClearStep::Compare => Event::Compared(self.comparator.set(u64::MAX)),
                },
                State::AwaitingClear(_) => Event::Drained(self.observe_clear()?),
                _ => return Ok(()),
            };
            self.state.advance(event)?;
        }
    }

    fn observe_clear(&self) -> Result<bool, Failure> {
        if self.local.enabled() {
            return Err(Failure::Unconfirmed);
        }
        for _ in 0..OBSERVATIONS {
            if !self.local.pending() {
                return Ok(true);
            }
            core::hint::spin_loop();
        }
        // The comparator write was confirmed. A retry only observes drain.
        Ok(false)
    }
}

impl StopTimer for Timer<'_> {
    fn clock(&self) -> &Clock {
        self.counter.clock()
    }

    fn coverage(&mut self) -> Result<Deadline<'_>, Failure> {
        self.context()?;
        let count = self.state.deadline().ok_or(Failure::Busy)?;
        if !self.local.enabled()
            || self
                .comparator
                .read_comparison()
                .is_some_and(|actual| actual != count)
        {
            return Err(Failure::Unconfirmed);
        }
        Ok(self.clock().deadline(count))
    }

    /// Record the due original comparison and stop its interrupt delivery.
    /// An early or stale pending hint leaves the confirmed comparison live.
    /// Ordinary execution settles the retained comparison via `stop_due`.
    ///
    /// # Safety
    /// The caller can make ordinary progress on this owner after IRQ return.
    /// Masking this line preserves any independent stop or wake obligations.
    unsafe fn accept_interrupt<'frame>(
        &mut self,
        interrupt: Interrupt<'frame>,
    ) -> Result<Option<TimerReceipt<'frame>>, Failure> {
        if interrupt.cause() != Cause::Timer
            || interrupt.processor().get() as u64 != self.local.hart()
            || !self.local.enabled()
        {
            return Err(Failure::Context);
        }
        let target = self.state.deadline().ok_or(Failure::Busy)?;
        let now = self
            .counter
            .clock()
            .sample_on_interrupt(&interrupt)
            .map(|sample| sample.count())
            .ok_or(Failure::Context)?;
        if now < target || !self.local.pending() {
            return Ok(None);
        }
        self.state.advance(Event::Shut)?;
        unsafe { self.local.set(false) };
        self.state.advance(Event::Masked(!self.local.enabled()))?;
        Ok(Some(unsafe { TimerReceipt::accepted(interrupt) }))
    }

    unsafe fn settle_idle(&mut self) -> Result<ReminderProgress, Failure> {
        unsafe { self.clear()? };
        Ok(ReminderProgress::Idle)
    }
}

unsafe impl AbsoluteTimer for Timer<'_> {
    type Failure = Failure;

    fn arm_at(&mut self, deadline: Deadline<'_>) -> Result<(), Failure> {
        let target = self
            .counter
            .clock()
            .count_for(deadline)
            .ok_or(Failure::Scope)?;
        let now = self.counter()?;
        self.state.advance(Event::Arm { now, target })?;
        self.drive()
    }

    fn advance_deadline(&mut self, deadline: Deadline<'_>) -> Result<(), Failure> {
        let target = self
            .counter
            .clock()
            .count_for(deadline)
            .ok_or(Failure::Scope)?;
        let previous = self.state.deadline().ok_or(Failure::Busy)?;
        let now = self.counter()?;
        if now >= previous || target > previous {
            return Err(Failure::Busy);
        }
        self.state.advance(Event::Rearm { now, target })?;
        self.drive()
    }

    fn confirmed_deadline(&self) -> Result<Option<Deadline<'_>>, Failure> {
        self.context()?;
        match self.state {
            State::Idle => Ok(None),
            State::Armed(target) => Ok(Some(self.counter.clock().deadline(target))),
            _ => Err(Failure::Busy),
        }
    }

    fn due(&self) -> Result<bool, Failure> {
        self.context()?;
        let deadline = self.state.deadline().ok_or(Failure::Busy)?;
        Ok(self.counter()? >= deadline)
    }

    fn pending_effect(&self) -> Result<Option<TimerEffect>, Failure> {
        self.context()?;
        Ok(match self.state {
            State::Programming(program) | State::Uncertain(Effect::Programming(program)) => {
                Some(TimerEffect::Programming {
                    previous: program.previous,
                    requested: program.requested,
                })
            }
            State::Clearing(_)
            | State::AwaitingClear(_)
            | State::Uncertain(Effect::Clearing(_)) => Some(TimerEffect::Clearing),
            State::Inherited(_) | State::Idle | State::Armed(_) => None,
        })
    }

    fn confirm_effect(&mut self) -> Result<(), Failure> {
        self.context()?;
        self.confirm_native_effect()
    }

    unsafe fn clear(&mut self) -> Result<(), Failure> {
        self.context()?;
        if self.pending_effect()? == Some(TimerEffect::Clearing) {
            return self.confirm_effect();
        }
        if self.state == State::Idle {
            return (!self.local.enabled() && !self.local.pending())
                .then_some(())
                .ok_or(Failure::Unconfirmed);
        }
        self.state.advance(Event::Shut)?;
        self.drive()
    }

    unsafe fn stop_due(&mut self) -> Result<(), Failure> {
        let deadline = match self.state {
            State::Armed(target) => target,
            State::Clearing(Clearing {
                prior: Prior::Armed(_),
                ..
            })
            | State::AwaitingClear(Prior::Armed(_)) => return self.confirm_effect(),
            State::Uncertain(Effect::Clearing(clear)) if matches!(clear.prior, Prior::Armed(_)) => {
                return self.confirm_effect();
            }
            _ => return Err(Failure::Busy),
        };
        if self.counter()? < deadline {
            return Err(Failure::Busy);
        }
        unsafe { self.clear() }
    }
}

unsafe impl<'a> metal::interrupt::treaty::reception::timer::UserTimer<'a> for Timer<'a> {
    fn source_clock(&self) -> &'a Clock {
        self.source_clock()
    }
    fn idle(&self) -> bool {
        self.state() == State::Idle
    }
    fn pending(&self) -> Result<bool, Failure> {
        self.pending()
    }
}
