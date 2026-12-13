//! Server runtime installation and publication at the admitted entry.

use crate::processor::execution::runtime::InstallError;

pub(in crate::processor) use crate::processor::entry::EntryControl;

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
pub(in crate::processor) unsafe trait RuntimeInstallation {
    type Controls: Copy + Eq;

    /// Qualify each access using the material that was originally installed.
    fn ordinary_context(&self) -> bool;
    fn interrupt_context(&self, observed: Self::Controls) -> bool;
    fn stop_ready(&self) -> bool;
    fn qualified(&self) -> bool;
    fn required(&self) -> Self::Controls;
    unsafe fn apply(&'static self) -> Result<(), InstallError>;
    fn observe(&self) -> Option<Self::Controls>;
}
