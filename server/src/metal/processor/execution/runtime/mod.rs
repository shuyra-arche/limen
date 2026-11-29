//! Installed runtime entry, original capture and common return relation.

mod capture;
pub(crate) use capture::{Capture, Handler};
pub use capture::{Entry, Interrupt};

#[cfg(target_arch = "riscv64")]
pub use super::backend::runtime::Sources;
pub use super::backend::runtime::RuntimeTrap;
pub(in crate::metal::processor) use super::backend::runtime::request_return;

use crate::metal::processor::treaty::ProcessorId;

use super::{
    backend::continuation::Frame,
    continuation::{Continuation, Suspension},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InstallError {
    Context,
    Occupied,
}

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
        frame.return_to(unsafe { self.dispatcher.saved() });
    }
}
