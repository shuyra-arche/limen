//! Native machine entry controls and the shared entry ABI.

// Native terminal/IRQ entries address these exact shared storage positions.
// They do not confer ordinary runtime access to that storage.
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
#[doc(hidden)]
pub use super::{execution::terminal::trap::SECONDARY, executor::local::PANIC_OFFSET};

pub mod arm;
pub mod riscv64;
pub mod x86_64;

/// The actual control representation and its initial machine qualification.
///
/// # Safety
/// The implementation must observe the executing processor's real entry
/// controls, reject an incompatible entry profile, and never substitute an
/// expected value for an observation. These operations are used only in the
/// trusted privileged image. They do not grant storage or install an entry.
pub unsafe trait EntryControl {
    type Controls: Copy + Eq;

    /// Observe the actual current entry controls without changing them.
    fn observe() -> Option<Self::Controls>;

    /// Check the initial native profile and return the required terminal
    /// controls. The shared admission must still observe and compare them,
    /// and check the original stack bounds.
    fn initial() -> Option<Self::Controls>;
}
