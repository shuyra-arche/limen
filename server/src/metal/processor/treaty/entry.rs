//! Server runtime installation and publication at the admitted entry.

use crate::metal::processor::execution::runtime::InstallError;

pub(in crate::metal::processor) use metal::processor::entry::EntryControl;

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
