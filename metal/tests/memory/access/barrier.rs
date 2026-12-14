//! The Host test checks the Image symbol and selected provider dispatch.
//! It does not establish any device's completion or physical timing.

use core::{
    ptr,
    sync::atomic::{AtomicUsize, Ordering::SeqCst},
};
use metal::memory::{
    access::treaty::register,
    register::{DeviceBarrier, DeviceBarrierOperation},
};

struct Observed;
static CALLS: AtomicUsize = AtomicUsize::new(0);

// This test is restricted to the x86-64 Linux Host and executes the same
// native ordering instruction as the x86 backend before recording dispatch.
unsafe impl DeviceBarrier for Observed {
    fn synchronize() {
        unsafe { core::arch::asm!("mfence", options(nostack, preserves_flags)) }
        CALLS.fetch_add(1, SeqCst);
    }
}

metal::memory::access::assembly::limen_device_barrier!(Observed);

#[test]
fn assembly_binding_drives_the_original_device_ordering_consumer() {
    let original: &DeviceBarrierOperation = &LIMEN_DEVICE_BARRIER;
    let compatibility: &register::DeviceBarrierOperation = original;
    assert!(ptr::eq(original, compatibility));
    assert_eq!(CALLS.load(SeqCst), 0);

    register::synchronize_device();
    assert_eq!(CALLS.load(SeqCst), 1);

    compatibility.synchronize();
    assert_eq!(CALLS.load(SeqCst), 2);
}
