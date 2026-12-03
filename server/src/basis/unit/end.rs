//! The one terminal value retained after the execution binding is returned.
use limen_treaty::model::InternalAddress;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum End {
    #[cfg(all(target_arch = "riscv64", limen_target))]
    Faulted(ExecutionFault),
    Returned {
        value: u64,
    },
    Cancelled,
}

/// The normalized value an observer may keep after all machine state is gone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExecutionFault {
    pub instruction: Option<InternalAddress>,
    pub cause: ExecutionCause,
    pub reason: FaultReason,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExecutionCause {
    Page,
    Access,
    Misaligned,
    IllegalInstruction,
    Other,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FaultReason {
    Unsupported,
    MissingInformation,
    InspectionUnavailable,
    NoRecoveryPath,
    DeliveryUnavailable,
    SourceShut,
    TimedOut,
    HandlerGone,
}

#[cfg(all(target_arch = "riscv64", limen_target))]
impl ExecutionFault {
    /// The captured instruction and fault address belong to supervisor Work.
    /// They remain available to its trusted dispatcher in the machine report.
    pub(crate) fn kernel_page(reason: FaultReason) -> Self {
        Self {
            instruction: None,
            cause: ExecutionCause::Page,
            reason,
        }
    }
}
