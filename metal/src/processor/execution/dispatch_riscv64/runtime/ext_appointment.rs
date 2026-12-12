//! An appointed original PLIC context and its actual platform device service.

use core::{
    cell::UnsafeCell,
    marker::PhantomData,
    ptr,
    sync::atomic::{AtomicBool, Ordering},
};

use crate::{
    boot::handoff::terminal_for_trap,
    interrupt::{
        riscv64::{
            external::{
                Barrier,
                controller::{Failure, UserAccess, UserController, UserReceiver},
            },
            internal::supervisor::{self, Reception},
        },
        treaty::{ClaimConfirmation, ClaimId, Completion, HardwareClaim, Receive},
    },
    memory::access::treaty::register::{RegisterMapping, RegisterWindow},
    processor::{execution::runtime::RuntimeTrap, treaty::ProcessorId},
};

#[cfg(limen_firmware = "sbi")]
use super::doorbell::UserIpiStorage;
use super::{
    appointment::{ActiveTimer as TimerAppointment, NativeUserStep, TimerSlot},
    external::{ExternalEntryError, UserExternalReturn, UserPlicCapture, before_window, captured},
    user::{
        UserCapture, UserContinuation, UserReport, UserSource, UserTimedReturn, UserTimerCapture,
    },
};

/// Borrow the original retained PLIC mapping without exporting its ownership.
pub trait PlicAperture {
    fn window(&mut self) -> RegisterWindow<'_>;
}

impl<R> PlicAperture for RegisterMapping<R> {
    fn window(&mut self) -> RegisterWindow<'_> {
        RegisterMapping::window(self)
    }
}

/// The local device owner's bounded service and its platform completion proof.
/// Both operate on the actual original claim, not on a raw interrupt number.
pub struct PlicService {
    pub service: fn(ClaimId) -> Result<(), Failure>,
    pub confirmation: fn(ClaimId) -> ClaimConfirmation,
}

pub struct UserPlicResources<C: UserController> {
    pub controller: C,
    pub destination: C::Destination,
    pub local: Reception,
    pub mapping: &'static mut dyn PlicAperture,
    pub device: PlicService,
}

pub struct UserPlicStorage<C: UserController> {
    used: AtomicBool,
    position: UnsafeCell<Option<Appointment<C>>>,
}

// Only the unique installed Runtime may access the source and its retained
// native obligation after atomic admission; that Runtime is hart-local.
unsafe impl<C: UserController> Sync for UserPlicStorage<C> {}

impl<C: UserController> UserPlicStorage<C> {
    pub const EMPTY: Self = Self {
        used: AtomicBool::new(false),
        position: UnsafeCell::new(None),
    };
}

struct Appointment<C: UserController> {
    resources: UserPlicResources<C>,
    observed: UserPlicObservation,
    debt: Option<Debt>,
}

pub(super) enum Debt {
    Entry {
        _unentered: UserContinuation,
    },
    Trap {
        _frame: UserCapture,
        _claim: Option<ClaimId>,
    },
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct UserPlicObservation {
    pub before_entry: u64,
    pub interruptions: u64,
    pub last: Option<(ClaimId, UserReport)>,
}

#[must_use]
pub struct UserPlicLease<C: UserController> {
    runtime: &'static RuntimeTrap,
    processor: ProcessorId,
    storage: &'static UserPlicStorage<C>,
    local: PhantomData<*mut ()>,
}

impl<C: UserController> UserPlicLease<C> {
    fn current(&self) -> bool {
        self.runtime.appointment_owner() == Some(self.processor)
            && self
                .runtime
                .user_appointment()
                .external
                .is_some_and(|storage| ptr::addr_eq(storage, self.storage as &dyn ExternalSlot))
    }

    pub fn observe(&self) -> Option<UserPlicObservation> {
        if !self.current() {
            return None;
        }
        unsafe { (*self.storage.position.get()).as_ref() }.map(|owner| owner.observed)
    }

    /// Settle a late device hint outside User, leaving the original source
    /// and any unconfirmed claim with this appointment.
    pub fn service_pending(&self) -> Result<bool, Failure> {
        if !self.current() || !supervisor::all_masked() {
            return Err(Failure::Scope);
        }
        let owner = unsafe { (*self.storage.position.get()).as_mut() }.ok_or(Failure::Scope)?;
        if owner.debt.is_some() {
            return Err(Failure::Unconfirmed);
        }
        let resources = &mut owner.resources;
        let mut mapping = resources.mapping.window();
        let mut access = unsafe { resources.controller.access(&mut mapping, Barrier::native()) }?;
        let pending = access.pending_hint(C::index(resources.destination), &resources.local);
        let mut receiver = access.receiver(resources.destination, &resources.local)?;
        if let Some(claim) = receiver.pending_claim()? {
            settle::<<C::Access<'_> as UserAccess>::Receiver<'_>>(claim, &resources.device)?;
            return Ok(true);
        }
        if !pending? {
            return Ok(false);
        }
        settle_older(&mut receiver, &resources.device)?;
        Ok(true)
    }

    /// Return the original admitted controller, line and mapping. Only the
    /// original platform owner may subsequently retire their separate route.
    pub fn retire(self) -> Result<UserPlicResources<C>, Self> {
        if !self.current() || !supervisor::all_masked() {
            return Err(self);
        }
        let position = unsafe { &mut *self.storage.position.get() };
        let Some(owner) = position.as_mut() else {
            return Err(self);
        };
        if owner.debt.is_some() || owner.resources.pending() != Ok(false) {
            return Err(self);
        }
        let original = position.take().expect("qualified external appointment");
        unsafe { (*self.runtime.material.user_appointment.get()).external = None };
        self.storage.used.store(false, Ordering::Release);
        Ok(original.resources)
    }
}

impl<C: UserController> UserPlicResources<C> {
    fn pending(&mut self) -> Result<bool, Failure> {
        let mut mapping = self.mapping.window();
        let access = unsafe { self.controller.access(&mut mapping, Barrier::native()) }?;
        access.pending_hint(C::index(self.destination), &self.local)
    }
}

impl RuntimeTrap {
    /// Appoint the exact paused local context and its independently registered
    /// device routes. Existing owners retain all mapping and source authority.
    ///
    /// # Safety
    /// The caller owns the original controller, mapping and the claimed
    /// devices through settlement. The bounded device functions service only
    /// the matching original claim, supply actual platform acceptance and
    /// cannot yield, reenter the appointment, or change Room or native root.
    pub unsafe fn appoint_user_plic<C: UserController>(
        &'static self,
        storage: &'static UserPlicStorage<C>,
        mut resources: UserPlicResources<C>,
    ) -> Result<UserPlicLease<C>, UserPlicResources<C>> {
        let Some(processor) = self.appointment_owner() else {
            return Err(resources);
        };
        if !self.material.sources.external()
            || !supervisor::all_masked()
            || resources.pending().is_err()
            || self.user_appointment().external.is_some()
        {
            return Err(resources);
        }
        if storage
            .used
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(resources);
        }
        unsafe {
            *storage.position.get() = Some(Appointment {
                resources,
                observed: UserPlicObservation::default(),
                debt: None,
            });
            (*self.material.user_appointment.get()).external = Some(storage);
        }
        Ok(UserPlicLease {
            runtime: self,
            processor,
            storage,
            local: PhantomData,
        })
    }

    pub(super) unsafe fn step_external(
        &'static self,
        continuation: UserContinuation,
        storage: &'static dyn ExternalSlot,
        timer: Option<&'static dyn TimerSlot>,
    ) -> Option<NativeUserStep> {
        let owner = unsafe { storage.owner() };
        let mut timer = timer.map(|storage| unsafe { storage.owner() });
        let result = unsafe {
            owner.step(
                self,
                continuation,
                timer.as_deref_mut(),
                UserSource::EXTERNAL,
            )
        };
        owner.finish(result, timer)
    }

    #[cfg(limen_firmware = "sbi")]
    pub(super) unsafe fn step_external_software(
        &'static self,
        continuation: UserContinuation,
        external: &'static dyn ExternalSlot,
        timer: Option<&'static dyn TimerSlot>,
        software: &'static UserIpiStorage,
    ) -> Option<NativeUserStep> {
        let (step, notice, recheck) = {
            let software =
                unsafe { (*software.position.get()).as_mut() }.expect("original software owner");
            let (step, notice) = match software.open() {
                Ok(()) => {
                    let external = unsafe { external.owner() };
                    let mut timer = timer.map(|storage| unsafe { storage.owner() });
                    let result = unsafe {
                        external.step(
                            self,
                            continuation,
                            timer.as_deref_mut(),
                            UserSource::EXTERNAL_SOFTWARE,
                        )
                    };
                    match result {
                        Step::Trap(capture) => software.settle(capture),
                        other => {
                            // A timer or PLIC trap cannot acknowledge SSIP.
                            // The original mailbox still owns a pending hint.
                            if software.mask().is_err() {
                                external.retain(other.retain());
                                unconfirmed()
                            }
                            (external.finish(other, timer)?, None)
                        }
                    }
                }
                Err(error) => software.refused(continuation, error),
            };
            (step, notice, software.recheck)
        };
        if let Some(notice) = notice {
            recheck(notice);
        }
        Some(step)
    }
}

pub(super) trait ExternalSlot: Sync {
    /// # Safety
    /// Only the original local runtime may access its live appointment.
    /// Never reenter or retire the position while borrowed.
    unsafe fn owner(&self) -> &mut dyn Active;
}
impl<C: UserController> ExternalSlot for UserPlicStorage<C> {
    unsafe fn owner(&self) -> &mut dyn Active {
        unsafe { (*self.position.get()).as_mut() }.expect("original external owner")
    }
}
pub(super) trait Active {
    unsafe fn step(
        &mut self,
        trap: &'static RuntimeTrap,
        continuation: UserContinuation,
        timer: Option<&mut (dyn TimerAppointment + 'static)>,
        sources: UserSource,
    ) -> Step;
    fn finish(
        &mut self,
        result: Step,
        timer: Option<&mut (dyn TimerAppointment + 'static)>,
    ) -> Option<NativeUserStep>;
    fn retain(&mut self, debt: Debt);
}
impl<C: UserController> Active for Appointment<C> {
    fn retain(&mut self, debt: Debt) {
        self.debt = Some(debt);
    }

    unsafe fn step(
        &mut self,
        trap: &'static RuntimeTrap,
        continuation: UserContinuation,
        timer: Option<&mut (dyn TimerAppointment + 'static)>,
        sources: UserSource,
    ) -> Step {
        assert!(self.debt.is_none(), "unsettled external IRQ cannot reenter");
        let resources = &mut self.resources;
        let index = C::index(resources.destination);
        let mut mapping = resources.mapping.window();
        let mut access =
            match unsafe { resources.controller.access(&mut mapping, Barrier::native()) } {
                Ok(access) => access,
                Err(_) => {
                    self.debt = Some(Debt::Entry {
                        _unentered: continuation,
                    });
                    unconfirmed()
                }
            };
        let result = (|| {
            if unsafe { access.resume_reception(index, &mut resources.local) }.is_err() {
                return Step::Retained(Debt::Entry {
                    _unentered: continuation,
                });
            }
            let Ok(mut receiver) = access.receiver(resources.destination, &resources.local) else {
                return Step::Retained(Debt::Entry {
                    _unentered: continuation,
                });
            };
            // A pending hint observed before the native entry still belongs
            // to the device. It cannot label a capture from another source.
            match before_window(&receiver) {
                Ok(()) => {}
                Err(ExternalEntryError::Pending) => {
                    if settle_older(&mut receiver, &resources.device).is_ok() {
                        return Step::Older(continuation);
                    }
                    return Step::Retained(Debt::Entry {
                        _unentered: continuation,
                    });
                }
                Err(ExternalEntryError::Rejected(_)) => {
                    return Step::Retained(Debt::Entry {
                        _unentered: continuation,
                    });
                }
            }
            let capture = if let Some(timer) = timer {
                match unsafe { timer.enter(trap, continuation, sources) } {
                    Ok(UserTimedReturn::Timer(capture)) => return Step::Timed(capture),
                    Ok(UserTimedReturn::Trap(capture)) => capture,
                    Err(original) => return Step::Refused(original),
                }
            } else {
                match unsafe { trap.capture_user(continuation, sources) } {
                    Ok(capture) => capture,
                    Err((original, _)) => {
                        return Step::Retained(Debt::Entry {
                            _unentered: original,
                        });
                    }
                }
            };
            match captured(&mut receiver, capture) {
                UserExternalReturn::Trap(capture) => Step::Trap(capture),
                UserExternalReturn::External(capture) => native(capture, &resources.device),
            }
        })();

        if let Step::Retained(debt) = result {
            self.debt = Some(debt);
            unconfirmed()
        }
        if access.pause_reception(index, &mut resources.local).is_err() {
            self.debt = Some(result.retain());
            unconfirmed()
        }
        result
    }

    fn finish(
        &mut self,
        result: Step,
        timer: Option<&mut (dyn TimerAppointment + 'static)>,
    ) -> Option<NativeUserStep> {
        Some(match result {
            Step::Trap(capture) => NativeUserStep::Trap(capture),
            Step::Older(original) => {
                self.observed.before_entry = self.observed.before_entry.saturating_add(1);
                NativeUserStep::Recheck(original)
            }
            Step::Captured(capture) => {
                let report = capture.report();
                self.observed.interruptions = self.observed.interruptions.saturating_add(1);
                self.observed.last = Some((capture.claim(), report));
                NativeUserStep::Interrupted {
                    next: capture.resume().ok(),
                    pc: report.pc,
                }
            }
            Step::Timed(capture) => timer.expect("original timer owner").interrupted(capture),
            Step::Refused(_) => return None,
            Step::Retained(_) => unreachable!("unconfirmed source cannot resume"),
        })
    }
}

pub(super) enum Step {
    Trap(UserCapture),
    Older(UserContinuation),
    Captured(super::external::UserExternalCapture),
    Timed(UserTimerCapture),
    Refused(UserContinuation),
    Retained(Debt),
}

impl Step {
    fn retain(self) -> Debt {
        match self {
            Self::Trap(frame) => Debt::Trap {
                _frame: frame,
                _claim: None,
            },
            Self::Older(original) | Self::Refused(original) => Debt::Entry {
                _unentered: original,
            },
            Self::Captured(capture) => {
                let claim = capture.claim;
                Debt::Trap {
                    _frame: capture.capture,
                    _claim: Some(claim),
                }
            }
            Self::Timed(capture) => Debt::Trap {
                _frame: capture.capture,
                _claim: None,
            },
            Self::Retained(debt) => debt,
        }
    }
}

fn native<R: UserReceiver>(mut capture: UserPlicCapture<'_, R>, device: &PlicService) -> Step {
    let settled = (|| {
        let claim = capture.claim()?.ok_or(Failure::Busy)?;
        settle::<R>(claim, device)
    })();
    let original = if settled.is_ok() {
        match capture.settle() {
            Ok(settled) => return Step::Captured(settled),
            Err((capture, _)) => capture,
        }
    } else {
        capture
    };
    Step::Retained(Debt::Trap {
        _frame: original.capture,
        _claim: original.original,
    })
}

fn settle_older<R: UserReceiver>(receiver: &mut R, device: &PlicService) -> Result<(), Failure> {
    settle::<R>(receiver.receive()?.ok_or(Failure::Busy)?, device)
}

fn settle<'a, R: UserReceiver + 'a>(
    mut claim: R::Claim<'a>,
    device: &PlicService,
) -> Result<(), Failure> {
    if !R::expected(&claim) {
        return Err(Failure::Scope);
    }
    let id = claim.identity();
    match HardwareClaim::confirm(&mut claim, ClaimConfirmation::observe(id)) {
        Ok(Completion::AwaitingAcceptance) => {}
        Err(Failure::Busy) => {
            (device.service)(id)?;
            unsafe { claim.finish() }?;
        }
        Ok(_) => return Err(Failure::Unconfirmed),
        Err(error) => return Err(error),
    }
    match HardwareClaim::confirm(&mut claim, (device.confirmation)(id))? {
        Completion::Settled => Ok(()),
        Completion::AwaitingObservation | Completion::AwaitingAcceptance => {
            Err(Failure::Unconfirmed)
        }
    }
}

fn unconfirmed() -> ! {
    terminal_for_trap().reject(format_args!(
        "FAIL Limen published User external settlement\n"
    ))
}
