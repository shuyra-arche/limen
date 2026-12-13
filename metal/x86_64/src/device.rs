//! Order memory and device accesses on the current processor.
//! Posted writes still require the controller's own completion protocol.

pub struct Barrier;

unsafe impl metal::memory::register::DeviceBarrier for Barrier {
    fn synchronize() {
        unsafe { core::arch::asm!("mfence", options(nostack, preserves_flags)) }
    }
}
