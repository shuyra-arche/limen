//! One appointed original software receiver and its own mailbox consumer.

use core::{
    cell::UnsafeCell,
    marker::PhantomData,
    ptr,
    sync::atomic::{AtomicBool, Ordering},
};

use crate::metal::{
    interrupt::riscv64::internal::{
        ipi::{Error as ReceptionError, Receiver},
        supervisor,
    },
    platform::handoff::terminal_for_trap,
    processor::{execution::runtime::RuntimeTrap, treaty::ProcessorId},
};

use super::{
    appointment::{NativeUserStep, UserTimerStorage},
    software::{SoftwareEntryError, UserIpiCapture, UserIpiReturn, open},
    user::{UserCapture, UserContinuation, UserReport, UserSource, UserTimedReturn},
};

/// The observation says where reception occurred, not which sender or
/// mailbox item caused the potentially coalesced signal.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UserDoorbell {
    BeforeEntry,
    Interrupted,
    OutsideUser,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct UserIpiObservation {
    pub before_entry: u64,
    pub interruptions: u64,
    pub last: Option<UserReport>,
}

pub struct UserIpiStorage {
    used: AtomicBool,
    pub(super) position: UnsafeCell<Option<Appointment>>,
}

// Admission reserves the sole position for an installed Runtime. Only its
// original ordinary hart accesses the record or moves the real receiver.
unsafe impl Sync for UserIpiStorage {}

impl UserIpiStorage {
    pub const EMPTY: Self = Self {
        used: AtomicBool::new(false),
        position: UnsafeCell::new(None),
    };
}

pub(super) struct Appointment {
    receiver: Receiver,
    pub(super) recheck: fn(UserDoorbell),
    observed: UserIpiObservation,
    debt: Option<Debt>,
}

enum Debt {
    Entry { _unentered: UserContinuation },
    Return { _captured: UserCapture },
}

#[must_use]
pub struct UserIpiLease {
    runtime: &'static RuntimeTrap,
    processor: ProcessorId,
    storage: &'static UserIpiStorage,
    local: PhantomData<*mut ()>,
}

impl UserIpiLease {
    fn current(&self) -> bool {
        self.runtime.appointment_owner() == Some(self.processor)
            && self
                .runtime
                .user_appointment()
                .software
                .is_some_and(|storage| ptr::eq(storage, self.storage))
    }

    pub fn observe(&self) -> Option<UserIpiObservation> {
        if !self.current() {
            return None;
        }
        unsafe { (*self.storage.position.get()).as_ref() }.map(|owner| owner.observed)
    }

    /// Service a real late hint for this mailbox without requiring a new
    /// User occupation. A retained unconfirmed native frame cannot use this
    /// path to release its source.
    pub fn service_pending(&self) -> Result<bool, ReceptionError> {
        if !self.current() || !supervisor::all_masked() {
            return Err(ReceptionError::Scope);
        }
        let recheck = {
            let owner =
                unsafe { (*self.storage.position.get()).as_mut() }.ok_or(ReceptionError::Scope)?;
            if owner.debt.is_some() {
                return Err(ReceptionError::Unconfirmed);
            }
            if !owner.receiver.pending()? {
                return Ok(false);
            }
            if !clear_older(&mut owner.receiver) {
                return Err(ReceptionError::Unconfirmed);
            }
            owner.recheck
        };
        recheck(UserDoorbell::OutsideUser);
        Ok(true)
    }

    /// Transfer the original receiver back without discarding an older hint.
    pub fn retire(self) -> Result<Receiver, Self> {
        if !self.current() || !supervisor::all_masked() {
            return Err(self);
        }
        let position = unsafe { &mut *self.storage.position.get() };
        if !position
            .as_ref()
            .is_some_and(|owner| owner.debt.is_none() && owner.receiver.pending() == Ok(false))
        {
            return Err(self);
        }
        let owner = position.take().expect("qualified software appointment");
        unsafe { (*self.runtime.material.user_appointment.get()).software = None };
        self.storage.used.store(false, Ordering::Release);
        Ok(owner.receiver)
    }
}

impl RuntimeTrap {
    /// Appoint the real local receiver and its original mailbox's recheck.
    ///
    /// # Safety
    /// The caller owns this local line and original mailbox, with all other
    /// receiver users excluded. The bounded recheck observes retained work,
    /// not individual SBI send receipts. It preserves the current root,
    /// Room and native storage and never yields inside this operation.
    pub unsafe fn appoint_user_ipi(
        &'static self,
        storage: &'static UserIpiStorage,
        receiver: Receiver,
        recheck: fn(UserDoorbell),
    ) -> Result<UserIpiLease, Receiver> {
        let Some(processor) = self.appointment_owner() else {
            return Err(receiver);
        };
        if !self.material.sources.software()
            || receiver.pending().is_err()
            || !supervisor::all_masked()
            || self.user_appointment().software.is_some()
        {
            return Err(receiver);
        }
        if storage
            .used
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(receiver);
        }
        unsafe {
            *storage.position.get() = Some(Appointment {
                receiver,
                recheck,
                observed: UserIpiObservation::default(),
                debt: None,
            });
            (*self.material.user_appointment.get()).software = Some(storage);
        }
        Ok(UserIpiLease {
            runtime: self,
            processor,
            storage,
            local: PhantomData,
        })
    }

    pub(super) unsafe fn step_doorbell(
        &'static self,
        continuation: UserContinuation,
        storage: &'static UserIpiStorage,
    ) -> Option<NativeUserStep> {
        let owner = unsafe { (*storage.position.get()).as_mut() }.expect("original software owner");
        assert!(
            owner.debt.is_none(),
            "unsettled software IRQ cannot reenter"
        );
        // Drop the appointment borrow before invoking the actual mailbox.
        let recheck = owner.recheck;
        let (step, notice) = unsafe { owner.step(self, continuation) };
        if let Some(notice) = notice {
            recheck(notice);
        }
        Some(step)
    }

    pub(super) unsafe fn step_timer_software(
        &'static self,
        continuation: UserContinuation,
        timer: &'static UserTimerStorage,
        software: &'static UserIpiStorage,
    ) -> Option<NativeUserStep> {
        let (step, notice, recheck) = {
            let software =
                unsafe { (*software.position.get()).as_mut() }.expect("original software owner");
            let timer = unsafe { (*timer.position.get()).as_mut() }.expect("original timer owner");
            let result = match software.open() {
                Ok(()) => match unsafe { timer.enter(self, continuation, UserSource::SOFTWARE) } {
                    Ok(UserTimedReturn::Timer(capture)) => {
                        // Only the timer interrupted User. A concurrent SSIP
                        // remains the software owner's ordinary pending hint.
                        if software.mask().is_err() {
                            software.debt = Some(Debt::Return {
                                _captured: capture.capture,
                            });
                            unconfirmed()
                        }
                        (timer.interrupted(capture), None)
                    }
                    Ok(UserTimedReturn::Trap(capture)) => {
                        // The unused comparison is closed. Only a real SSIP
                        // capture can acknowledge the original software line.
                        software.settle(capture)
                    }
                    Err(unentered) => {
                        if software.mask().is_err() {
                            software.debt = Some(Debt::Entry {
                                _unentered: unentered,
                            });
                            unconfirmed()
                        }
                        return None;
                    }
                },
                Err(error) => software.refused(continuation, error),
            };
            (result.0, result.1, software.recheck)
        };
        if let Some(notice) = notice {
            recheck(notice);
        }
        Some(step)
    }
}

// SSIP can reassert between the clear and its readback. Recheck the same
// original receiver; the mailbox gets a hint, not a count of cleared bits.
const READBACK_ATTEMPTS: usize = 16;

fn clear_older(receiver: &mut Receiver) -> bool {
    for _ in 0..READBACK_ATTEMPTS {
        match receiver.acknowledge() {
            Ok(()) => return true,
            Err(ReceptionError::Unconfirmed) => {}
            Err(_) => return false,
        }
    }
    false
}

fn settle_original(mut capture: UserIpiCapture<'_>) -> Result<UserIpiReturn, UserIpiCapture<'_>> {
    for _ in 0..READBACK_ATTEMPTS {
        match capture.settle() {
            Ok(settled) => return Ok(settled),
            Err((original, ReceptionError::Unconfirmed)) => capture = original,
            Err((original, _)) => return Err(original),
        }
    }
    Err(capture)
}

impl Appointment {
    pub(super) fn open(&mut self) -> Result<(), SoftwareEntryError> {
        assert!(self.debt.is_none(), "unsettled software IRQ cannot reenter");
        open(&mut self.receiver)
    }

    pub(super) fn mask(&mut self) -> Result<(), ReceptionError> {
        self.receiver.mask()
    }

    pub(super) fn settle(
        &mut self,
        capture: UserCapture,
    ) -> (NativeUserStep, Option<UserDoorbell>) {
        let settled = settle_original(UserIpiCapture {
            receiver: &mut self.receiver,
            capture,
        })
        .map_err(|original| original.capture);
        self.finish(settled)
    }

    unsafe fn step(
        &mut self,
        trap: &'static RuntimeTrap,
        continuation: UserContinuation,
    ) -> (NativeUserStep, Option<UserDoorbell>) {
        let capture = match unsafe { trap.enter_user_software(continuation, &mut self.receiver) } {
            Ok(capture) => capture,
            Err((unentered, error)) => return self.refused(unentered, error),
        };
        let settled = settle_original(capture).map_err(|original| original.capture);
        self.finish(settled)
    }

    pub(super) fn refused(
        &mut self,
        unentered: UserContinuation,
        error: SoftwareEntryError,
    ) -> (NativeUserStep, Option<UserDoorbell>) {
        if matches!(error, SoftwareEntryError::Pending) && clear_older(&mut self.receiver) {
            self.observed.before_entry = self.observed.before_entry.saturating_add(1);
            return (
                NativeUserStep::Recheck(unentered),
                Some(UserDoorbell::BeforeEntry),
            );
        }
        self.debt = Some(Debt::Entry {
            _unentered: unentered,
        });
        unconfirmed()
    }

    fn finish(
        &mut self,
        settled: Result<UserIpiReturn, UserCapture>,
    ) -> (NativeUserStep, Option<UserDoorbell>) {
        match settled {
            Ok(UserIpiReturn::Trap(capture)) => (NativeUserStep::Trap(capture), None),
            Ok(UserIpiReturn::Software(capture)) => {
                let report = capture.report();
                self.observed.interruptions = self.observed.interruptions.saturating_add(1);
                self.observed.last = Some(report);
                (
                    NativeUserStep::Interrupted {
                        next: capture.resume().ok(),
                        pc: report.pc,
                    },
                    Some(UserDoorbell::Interrupted),
                )
            }
            Err(capture) => {
                self.debt = Some(Debt::Return { _captured: capture });
                unconfirmed()
            }
        }
    }
}

fn unconfirmed() -> ! {
    terminal_for_trap().reject(format_args!(
        "FAIL Limen published User software reception\n"
    ))
}
