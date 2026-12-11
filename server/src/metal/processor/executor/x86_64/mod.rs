pub(in crate::metal) mod entry;
pub(in crate::metal::processor) mod local;
#[cfg(limen_handoff = "uefi")]
pub(super) mod major;
pub(super) mod minor;

use metal::processor::entry::x86_64::StartupSet;

pub use minor::configure;

unsafe extern "Rust" {
    static LIMEN_X86_STARTUP: StartupSet;
}

fn startup() -> &'static StartupSet {
    unsafe { &LIMEN_X86_STARTUP }
}
