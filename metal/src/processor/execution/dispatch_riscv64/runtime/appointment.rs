//! Explicitly appointed local interrupt sources for the published User runner.

use core::{
    cell::UnsafeCell,
    marker::PhantomData,
    ptr,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use crate::{
    boot::handoff::terminal_for_trap,
    interrupt::riscv64::internal::timer::UserTimer,
    processor::{
        execution::runtime::RuntimeTrap,
        treaty::{ProcessorId, try_current_processor},
    },
};

use super::user::{
    TimedFrame, UserCapture, UserContinuation, UserReport, UserSource, UserTimedCapture,
    UserTimedReturn, UserTimerCapture, UserTimerError,
};

/// Original resident source supply. Its storage is separate from the vector
/// so unused platforms do not reserve retained-frame storage on each hart.
pub struct UserTimerStorage<T: UserTimer<'static> + 'static> {
    used: AtomicBool,
    pub(super) position: UnsafeCell<Option<Appointment<T>>>,
}

// Atomic admission grants at most one installed Runtime the position. None
// of the local access methods can reach it from another hart or trap stack.
unsafe impl<T: UserTimer<'static> + 'static> Sync for UserTimerStorage<T> {}

impl<T: UserTimer<'static> + 'static> UserTimerStorage<T> {
    pub const EMPTY: Self = Self {
        used: AtomicBool::new(false),
        position: UnsafeCell::new(None),
    };
}

#[derive(Clone, Copy)]
pub(super) struct UserAppointment {
    pub(super) timer: Option<&'static dyn TimerSlot>,
    pub(super) external: Option<&'static dyn super::ext_appointment::ExternalSlot>,
    #[cfg(limen_firmware = "sbi")]
    pub(super) software: Option<&'static super::doorbell::UserIpiStorage>,
}

impl UserAppointment {
    pub(super) const EMPTY: Self = Self {
        timer: None,
        external: None,
        #[cfg(limen_firmware = "sbi")]
        software: None,
    };
}

pub(super) struct Appointment<T: UserTimer<'static> + 'static> {
    timer: T,
    period: Duration,
    observed: UserTimerObservation,
    debt: Option<Debt>,
}

/// Fail-closed paths retain the original source and original frame rather
/// than reassociating an uncertain effect with a later Unit.
enum Debt {
    Entry { _unentered: UserContinuation },
    Return { _captured: TimedFrame },
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct UserTimerObservation {
    pub completed: u64,
    pub last: Option<(u64, UserReport)>,
}

/// Only the original, currently installed runtime may close this appointment.
#[must_use]
pub struct UserTimerLease<T: UserTimer<'static> + 'static> {
    runtime: &'static RuntimeTrap,
    processor: ProcessorId,
    storage: &'static UserTimerStorage<T>,
    local: PhantomData<*mut ()>,
}

impl<T: UserTimer<'static> + 'static> UserTimerLease<T> {
    fn current(&self) -> bool {
        self.runtime.appointment_owner() == Some(self.processor)
            && self
                .runtime
                .user_appointment()
                .timer
                .is_some_and(|storage| ptr::addr_eq(storage, self.storage as &dyn TimerSlot))
    }

    /// Diagnostics from completed comparisons only, never entry authority.
    pub fn observe(&self) -> Option<UserTimerObservation> {
        if !self.current() {
            return None;
        }
        unsafe { (*self.storage.position.get()).as_ref() }.map(|owner| owner.observed)
    }

    /// Return the same quiescent source to its earlier owner.
    pub fn retire(self) -> Result<T, Self> {
        if !self.current() {
            return Err(self);
        }
        let position = unsafe { &mut *self.storage.position.get() };
        if !position.as_ref().is_some_and(Appointment::idle) {
            return Err(self);
        }
        let owner = position.take().expect("qualified original User timer");
        unsafe { (*self.runtime.material.user_appointment.get()).timer = None };
        self.storage.used.store(false, Ordering::Release);
        Ok(owner.timer)
    }
}

impl<T: UserTimer<'static> + 'static> Appointment<T> {
    fn idle(&self) -> bool {
        self.debt.is_none() && self.timer.idle() && self.timer.pending() == Ok(false)
    }
}

pub(super) trait TimerSlot: Sync {
    /// # Safety
    /// Only the admitted local runtime may borrow the occupied position.
    /// Never reenter or retire the appointment during this borrow.
    unsafe fn owner(&self) -> &mut (dyn ActiveTimer + 'static);
}
impl<T: UserTimer<'static> + 'static> TimerSlot for UserTimerStorage<T> {
    unsafe fn owner(&self) -> &mut (dyn ActiveTimer + 'static) {
        unsafe { (*self.position.get()).as_mut() }.expect("original local timer")
    }
}
pub(super) trait ActiveTimer {
    unsafe fn enter(
        &mut self,
        runtime: &'static RuntimeTrap,
        continuation: UserContinuation,
        admitted: UserSource,
    ) -> Result<UserTimedReturn, UserContinuation>;
    fn interrupted(&mut self, capture: UserTimerCapture) -> NativeUserStep;
}
impl<T: UserTimer<'static> + 'static> ActiveTimer for Appointment<T> {
    unsafe fn enter(
        &mut self,
        runtime: &'static RuntimeTrap,
        continuation: UserContinuation,
        admitted: UserSource,
    ) -> Result<UserTimedReturn, UserContinuation> {
        assert!(self.debt.is_none(), "unresolved User timer cannot reenter");
        let clock = self.timer.source_clock();
        let Some(deadline) = clock.sample().and_then(|now| now.after(self.period)) else {
            return Err(continuation);
        };
        let frame = match unsafe {
            runtime.enter_user_timer(continuation, &mut self.timer, deadline, admitted)
        } {
            Ok(capture) => capture,
            Err((unentered, error)) => {
                if self.idle() {
                    return Err(unentered);
                }
                self.debt = Some(Debt::Entry {
                    _unentered: unentered,
                });
                unconfirmed(error)
            }
        };
        match frame.settle() {
            Ok(settled) => Ok(settled),
            Err((UserTimedCapture { frame, .. }, error)) => {
                self.debt = Some(Debt::Return { _captured: frame });
                unconfirmed(error)
            }
        }
    }

    fn interrupted(&mut self, capture: UserTimerCapture) -> NativeUserStep {
        let report = capture.report();
        self.observed.completed = self.observed.completed.saturating_add(1);
        self.observed.last = Some((capture.comparison(), report));
        NativeUserStep::Interrupted {
            next: capture.resume().ok(),
            pc: report.pc,
        }
    }
}

pub(in crate::processor) enum NativeUserStep {
    Trap(UserCapture),
    Recheck(UserContinuation),
    Interrupted {
        next: Option<UserContinuation>,
        pc: usize,
    },
}

impl RuntimeTrap {
    pub(super) fn user_appointment(&self) -> UserAppointment {
        unsafe { *self.material.user_appointment.get() }
    }

    pub(super) fn appointment_owner(&self) -> Option<ProcessorId> {
        RuntimeTrap::current().filter(|runtime| ptr::eq(self, *runtime))?;
        try_current_processor()
    }

    /// Appoint the original comparator exclusively to published User windows.
    ///
    /// # Safety
    /// The original local source has no other stop/wake obligation. Its
    /// clock and reception remain resident until the returned lease shuts it.
    pub unsafe fn appoint_user_timer<T: UserTimer<'static> + 'static>(
        &'static self,
        storage: &'static UserTimerStorage<T>,
        timer: T,
        period: Duration,
    ) -> Result<UserTimerLease<T>, T> {
        let Some(processor) = self.appointment_owner() else {
            return Err(timer);
        };
        if !self.material.sources.timer()
            || timer.source_clock().processor() != processor.get()
            || !timer.idle()
            || !timer.pending().is_ok_and(|pending| !pending)
            || !crate::interrupt::riscv64::internal::supervisor::all_masked()
            || timer
                .source_clock()
                .sample()
                .and_then(|now| now.after(period))
                .is_none()
            || period.is_zero()
            || self.user_appointment().timer.is_some()
        {
            return Err(timer);
        }
        if storage
            .used
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(timer);
        }
        unsafe {
            *storage.position.get() = Some(Appointment {
                timer,
                period,
                observed: UserTimerObservation::default(),
                debt: None,
            });
            (*self.material.user_appointment.get()).timer = Some(storage);
        }
        Ok(UserTimerLease {
            runtime: self,
            processor,
            storage,
            local: PhantomData,
        })
    }

    /// Called after the normal Room gate, not instead of it.
    pub(in crate::processor) unsafe fn step_published_user(
        &'static self,
        continuation: UserContinuation,
    ) -> Option<NativeUserStep> {
        self.check_user(&continuation, UserSource::MASKED).ok()?;
        let sources = self.user_appointment();
        if let Some(storage) = sources.external {
            #[cfg(limen_firmware = "sbi")]
            if let Some(software) = sources.software {
                return unsafe {
                    self.step_external_software(continuation, storage, sources.timer, software)
                };
            }
            return unsafe { self.step_external(continuation, storage, sources.timer) };
        }
        #[cfg(limen_firmware = "sbi")]
        if let Some(software) = sources.software {
            return match sources.timer {
                Some(timer) => unsafe { self.step_timer_software(continuation, timer, software) },
                None => unsafe { self.step_doorbell(continuation, software) },
            };
        }
        if let Some(storage) = sources.timer {
            return unsafe { self.step_timer(continuation, storage) };
        }
        unsafe { self.enter_user(continuation) }
            .ok()
            .map(NativeUserStep::Trap)
    }

    unsafe fn step_timer(
        &'static self,
        continuation: UserContinuation,
        storage: &'static dyn TimerSlot,
    ) -> Option<NativeUserStep> {
        let owner = unsafe { storage.owner() };
        Some(
            match unsafe { owner.enter(self, continuation, UserSource::MASKED) }.ok()? {
                UserTimedReturn::Trap(capture) => NativeUserStep::Trap(capture),
                UserTimedReturn::Timer(capture) => owner.interrupted(capture),
            },
        )
    }
}

/// The unconfirmed original effect may not escape to the ordinary dispatcher.
fn unconfirmed(error: UserTimerError) -> ! {
    terminal_for_trap().reject(format_args!(
        "FAIL Limen published User timer settlement: {error:?}\n"
    ))
}
