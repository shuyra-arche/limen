//! Order initialized code stores in a platform-qualified coherent RAM domain.

/// Only select for RAM that needs no writer-side data-cache clean.
pub struct CoherentRam;

// The Image qualifies coherence. This operation orders the data stores
// before notification. The receiving processor separately serializes fetch.
unsafe impl metal::memory::cache::InstructionPublication for CoherentRam {
    unsafe fn publish(_: *const u8, _: usize) {
        unsafe { core::arch::asm!("fence rw, rw", options(nostack)) };
    }
}
