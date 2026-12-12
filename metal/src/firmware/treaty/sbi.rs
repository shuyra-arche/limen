//! Admitted SBI capabilities and the calls they authorize.

#[cfg(limen_firmware = "sbi")]
use crate::{boot::treaty::sbi_transport, firmware::sbi::HartState};

/// A failed BASE call or invalid/unsupported version is not absence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProbeError {
    Firmware(isize),
    Version(usize),
}

/// An actual TIME call endpoint, admitted by the BASE probe. Exclusive
/// comparator authority remains with the consumer, not this service value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TimerService(pub(in crate::firmware) ());

/// An admitted HSM call endpoint, not authority over a particular target Hart.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HartService(pub(in crate::firmware) ());

/// A native SBI software interrupt service admitted by the BASE probe.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IpiService(pub(in crate::firmware) ());

/// Services reported by the running SBI implementation's BASE extension.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SbiServices {
    pub(in crate::firmware) hart_state_management: Result<Option<HartService>, ProbeError>,
    pub(in crate::firmware) timer: Result<Option<TimerService>, ProbeError>,
    pub(in crate::firmware) ipi: Result<Option<IpiService>, ProbeError>,
}

impl SbiServices {
    pub fn hart_state_management(self) -> Result<Option<HartService>, ProbeError> {
        self.hart_state_management
    }

    pub fn timer(self) -> Result<Option<TimerService>, ProbeError> {
        self.timer
    }

    pub fn ipi(self) -> Result<Option<IpiService>, ProbeError> {
        self.ipi
    }
}

#[cfg(limen_firmware = "sbi")]
/// Probe the running SBI implementation for its HSM, timer and IPI services.
/// The current CPU must be executing in the supported SBI supervisor environment.
pub fn platform_services() -> Result<SbiServices, ProbeError> {
    let found = unsafe { (sbi_transport().services)() }?;
    Ok(SbiServices {
        hart_state_management: found.hart.map(|present| present.then_some(HartService(()))),
        timer: found
            .timer
            .map(|present| present.then_some(TimerService(()))),
        ipi: found.ipi.map(|present| present.then_some(IpiService(()))),
    })
}

#[cfg(limen_firmware = "sbi")]
impl HartService {
    /// Check the live state of the exact Hart described by the caller.
    pub fn started(self, hart: usize) -> bool {
        unsafe { (sbi_transport().state)(hart) == Ok(HartState::Started) }
    }

    /// Observe whether SBI reports this hart fully stopped. The caller
    /// separately excludes restart and accounts for outstanding effects.
    pub fn is_stopped(self, hart: usize) -> Result<bool, isize> {
        unsafe { (sbi_transport().state)(hart) }.map(|state| state == HartState::Stopped)
    }

    /// Request a non-returning stop of the calling hart. Any returned SBI
    /// status indicates that the requested non-return did not occur.
    ///
    /// # Safety
    /// The caller owns the local hart's departure. Settle its native entry,
    /// masks, locks, readers and outstanding device obligations first, or
    /// hand those effects to a durable independent owner.
    pub unsafe fn stop_current(self) -> Result<!, isize> {
        Err(unsafe { (sbi_transport().stop)() })
    }

    pub(crate) fn start(self, hart: usize, address: usize, opaque: usize) -> Result<(), isize> {
        unsafe { (sbi_transport().start)(hart, address, opaque) }
    }
}

#[cfg(limen_firmware = "sbi")]
impl TimerService {
    /// # Safety
    /// The consumer owns the current Hart's comparator and its old obligations.
    pub unsafe fn set(self, count: u64) -> Result<(), isize> {
        unsafe { (sbi_transport().set_timer)(count) }
    }
}

#[cfg(limen_firmware = "sbi")]
impl IpiService {
    /// # Safety
    /// Retain the admitted destination and a pending issue record until
    /// firmware confirms delivery or the sender resolves the uncertainty.
    pub unsafe fn send(self, hart: usize) -> Result<(), isize> {
        unsafe { (sbi_transport().send)(hart) }
    }
}
