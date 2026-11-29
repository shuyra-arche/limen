//! Internal observation of the native machine entry controls.

use crate::metal::processor::execution::runtime::InstallError;

/// The actual control representation and its initial machine qualification.
///
/// # Safety
/// The implementation must observe the executing processor's real entry
/// controls, reject an incompatible entry profile, and never substitute an
/// expected value for an observation. These operations are used only in the
/// trusted privileged image. They do not grant storage or install an entry.
pub(in crate::metal::processor) unsafe trait EntryControl {
    type Controls: Copy + Eq;

    /// Observe the actual current entry controls without changing them.
    fn observe() -> Option<Self::Controls>;

    /// Check the initial native profile and return the required terminal
    /// controls. The shared admission must still observe and compare them,
    /// and check the original stack bounds.
    fn initial() -> Option<Self::Controls>;
}

/// Actual native installation, selected only for the linked ISA. The
/// common runtime owner retains the exclusive claim and publishes the
/// Executor only after matching native readback.
///
/// # Safety
/// `qualified` must inspect the original live entry and save/reception
/// constraints without changing them. `apply` may return an ordinary
/// error only before hardware has taken over the original material;
/// partial/uncertain effects must retain it and take the terminal path.
/// `observe` returns actual installed controls, not the expected value.
pub(in crate::metal::processor) unsafe trait RuntimeInstallation {
    type Controls: Copy + Eq;

    fn qualified(&self) -> bool;
    fn required(&self) -> Self::Controls;
    unsafe fn apply(&'static self) -> Result<(), InstallError>;
    fn observe(&self) -> Option<Self::Controls>;
}
