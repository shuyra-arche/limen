//! Common operations on already admitted interrupt hardware.

pub(super) mod absolute;
pub(super) mod claim;
pub(super) mod ipi;
pub(super) mod reminder;
pub(super) mod route;
mod source;
mod stop;
mod timer;

pub use absolute::{AbsoluteTimer, TimerEffect};
pub use claim::{ClaimConfirmation, ClaimId, Completion, HardwareClaim, Receive};
pub use ipi::{Issuance, NotifyProcessor};
pub use reminder::{Reminder, ReminderError, ReminderProgress};
pub use route::{RouteControl, RouteOperation, RouteState};
pub use source::{
    ApicFailure, ComparatorFailure, GicFailure, ReceptionFailure, StopFailure, StopSource,
};
pub use stop::StopTimer;
pub use timer::TimerReceipt;

#[cfg(all(limen_target, target_arch = "riscv64"))]
pub use super::riscv64::internal::supervisor::Supervisor;
