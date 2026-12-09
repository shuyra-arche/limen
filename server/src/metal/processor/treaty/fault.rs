//! Native translation fault observations.

use super::ProcessorId;
use limen_treaty::model::InternalAddress;

/// The attempted access reported by the original native capture.
/// Hardware cause registers and wire encodings belong to their own adapters.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PageFaultCause {
    Instruction,
    Load,
    Store,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PageFaultOrigin {
    Supervisor,
    User,
}

/// Facts captured before the handler ran. Only an original live frame and its
/// matching dispatcher Leave receipt can authorize retention or recovery.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PageFaultReport {
    pub origin: PageFaultOrigin,
    pub processor: ProcessorId,
    pub pc: InternalAddress,
    pub address: InternalAddress,
    pub cause: PageFaultCause,
    /// The original supervisor translation control on the RV64 provider.
    #[cfg(all(limen_target, target_arch = "riscv64"))]
    pub satp: u64,
}

/// Whether this provider can retain an original synchronous page-fault frame.
pub const fn page_fault_supported() -> bool {
    cfg!(all(limen_target, target_arch = "riscv64"))
}

#[cfg(not(all(limen_target, target_arch = "riscv64")))]
impl PageFaultReport {
    pub(crate) fn matches_context(self, _: crate::metal::memory::mmu::treaty::Context) -> bool {
        false
    }
}
