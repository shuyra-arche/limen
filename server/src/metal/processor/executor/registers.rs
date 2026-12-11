//! Immutable register operations of the original linked Image entry.

use metal::processor::local::RegisterSet;

unsafe extern "Rust" {
    static LIMEN_PROCESSOR_REGISTERS: RegisterSet;
}

pub(super) fn chosen() -> &'static RegisterSet {
    // The single linked Image supplies these initialized operations before
    // either the major or a minor enters native code.
    unsafe { &LIMEN_PROCESSOR_REGISTERS }
}
