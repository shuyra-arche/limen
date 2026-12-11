pub(in crate::metal) mod entry;
pub(in crate::metal::processor) mod local;
#[cfg(limen_handoff = "uefi")]
pub(super) mod major;
pub(super) mod minor;
pub use minor::LaunchLayout;

use metal::processor::entry::arm::StartupSet;

unsafe extern "Rust" {
    static LIMEN_ARM_STARTUP: StartupSet;
}

fn startup() -> &'static StartupSet {
    // The linked Image supplies these operations before the first EL1 entry.
    unsafe { &LIMEN_ARM_STARTUP }
}
