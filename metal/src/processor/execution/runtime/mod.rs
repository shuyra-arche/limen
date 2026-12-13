//! Installed runtime entry, original capture and common return relation.

mod capture;
mod installation;
use crate::processor::execution::dispatcher::Context;
use crate::processor::execution::transfer;
pub use capture::{Capture, Handler};
pub use capture::{Entry, Interrupt, PageFault};
pub use installation::{InstallError, RuntimeTrap};

pub(in crate::processor::execution) use super::backend::runtime::request_return;
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
pub(in crate::processor) use super::backend::runtime::user as integer_user;
#[cfg(target_arch = "riscv64")]
pub use super::backend::runtime::{
    PanicStack, Sources, UserCapture, UserContinuation, UserError, UserMemory, UserReport,
    UserStart, UserTimedCapture, UserTimedReturn, UserTimerCapture, UserTimerError,
};
#[cfg(all(target_arch = "riscv64", limen_firmware = "sbi"))]
pub use super::backend::runtime::{
    UserIpiCapture, UserIpiError, UserIpiReturn, UserSoftwareCapture,
};

use crate::processor::treaty::ProcessorId;

use super::{
    backend::Frame,
    continuation::{Continuation, Suspension},
};

/// The exact native return selection, constructed only after the owning
/// receiver and execution permission have accepted the original live frame.
pub(in crate::processor::execution) struct Return {
    dispatcher: &'static Context,
    retain: Option<&'static Continuation>,
}

impl Return {
    pub(in crate::processor::execution) fn select(
        slot: &mut Option<Self>,
        frame: &Frame,
        span: &core::ops::Range<usize>,
        dispatcher: &'static Context,
        retain: Option<&'static Continuation>,
    ) -> bool {
        if slot.is_some() || !(transfer::current().valid_for)(frame, span) {
            return false;
        }
        *slot = Some(Self { dispatcher, retain });
        true
    }

    /// # Safety
    /// The original accepted frame still belongs to this processor and this
    /// return relation; the dispatcher is suspended and any retained Unit
    /// continuation is exclusively writable by this capture.
    pub(in crate::processor::execution) unsafe fn complete(
        self,
        processor: ProcessorId,
        frame: &mut Frame,
    ) {
        if let Some(continuation) = self.retain {
            unsafe { continuation.retain(Suspension::new(processor, *frame)) };
        }
        unsafe { self.dispatcher.project(frame) };
    }
}

#[cfg(target_arch = "riscv64")]
pub use super::backend::runtime::{
    UserExternalCapture, UserExternalError, UserExternalReturn, UserPlicCapture,
};

#[cfg(target_arch = "riscv64")]
pub(in crate::processor) use super::backend::runtime::NativeUserStep;
#[cfg(target_arch = "riscv64")]
pub use super::backend::runtime::{UserTimerLease, UserTimerObservation, UserTimerStorage};

#[cfg(all(target_arch = "riscv64", limen_firmware = "sbi"))]
pub use super::backend::runtime::{UserDoorbell, UserIpiLease, UserIpiObservation, UserIpiStorage};

#[cfg(target_arch = "riscv64")]
pub use super::backend::runtime::{
    PlicAperture, PlicService, UserPlicLease, UserPlicObservation, UserPlicResources,
    UserPlicStorage,
};
