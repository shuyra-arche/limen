//! Installed runtime entry, original capture and common return relation.

mod capture;
mod installation;
pub(crate) use capture::{Capture, Handler};
pub use capture::{Entry, Interrupt, PageFault};
pub use installation::{InstallError, RuntimeTrap};

pub(in crate::metal::processor) use super::backend::runtime::request_return;
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
pub(in crate::metal::processor) use super::backend::runtime::user as integer_user;
#[cfg(target_arch = "riscv64")]
pub use super::backend::runtime::{
    PanicStack, Sources, UserCapture, UserContinuation, UserError, UserMemory, UserReport,
    UserStart, UserTimedCapture, UserTimedReturn, UserTimerCapture, UserTimerError,
};
#[cfg(all(target_arch = "riscv64", limen_firmware = "sbi"))]
pub use super::backend::runtime::{
    UserIpiCapture, UserIpiError, UserIpiReturn, UserSoftwareCapture,
};

use crate::metal::processor::treaty::{ProcessorId, execution::NativeFrame};

use super::{
    backend::continuation::Frame,
    continuation::{Continuation, Suspension},
};

/// The exact native return selection, constructed only after the owning
/// receiver and execution permission have accepted the original live frame.
pub(in crate::metal::processor::execution) struct Return {
    dispatcher: &'static Continuation,
    retain: Option<&'static Continuation>,
}

impl Return {
    pub(in crate::metal::processor::execution) fn new(
        dispatcher: &'static Continuation,
        retain: Option<&'static Continuation>,
    ) -> Self {
        Self { dispatcher, retain }
    }

    /// # Safety
    /// The original accepted frame still belongs to this processor and this
    /// return relation; the dispatcher is suspended and any retained Unit
    /// continuation is exclusively writable by this capture.
    pub(in crate::metal::processor::execution) unsafe fn complete(
        self,
        processor: ProcessorId,
        frame: &mut Frame,
    ) {
        if let Some(continuation) = self.retain {
            unsafe { continuation.retain(Suspension::new(processor, *frame)) };
        }
        unsafe { frame.return_to(self.dispatcher.saved()) };
    }
}

#[cfg(target_arch = "riscv64")]
pub use super::backend::runtime::{
    UserExternalCapture, UserExternalError, UserExternalReturn, UserPlicCapture,
};

#[cfg(target_arch = "riscv64")]
pub(in crate::metal::processor) use super::backend::runtime::NativeUserStep;
#[cfg(target_arch = "riscv64")]
pub use super::backend::runtime::{UserTimerLease, UserTimerObservation, UserTimerStorage};

#[cfg(all(target_arch = "riscv64", limen_firmware = "sbi"))]
pub use super::backend::runtime::{UserDoorbell, UserIpiLease, UserIpiObservation, UserIpiStorage};

#[cfg(target_arch = "riscv64")]
pub use super::backend::runtime::{
    PlicAperture, PlicService, UserPlicLease, UserPlicObservation, UserPlicResources,
    UserPlicStorage,
};
