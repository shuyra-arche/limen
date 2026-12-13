//! Check live supervisor line transitions without taking a second PLIC claim.
use core::sync::atomic::{AtomicBool, Ordering::Relaxed};
use metal::interrupt::treaty::reception::{registers::SupervisorRegisters, supervisor::Cause};
use metal_platform::qemu::riscv64::SupervisorRegisters as Native;

pub struct Observed;
static OPENED: AtomicBool = AtomicBool::new(false);
static CLOSED: AtomicBool = AtomicBool::new(false);

pub fn verify() {
    assert!(OPENED.load(Relaxed));
    assert!(CLOSED.load(Relaxed));
}

// The original supervisor retains the CSR bank and interrupt identity.
unsafe impl SupervisorRegisters for Observed {
    fn mask(cause: Cause) -> usize {
        Native::mask(cause)
    }
    fn decode(raw: usize) -> Option<Cause> {
        Native::decode(raw)
    }
    unsafe fn enabled() -> usize {
        unsafe { Native::enabled() }
    }
    unsafe fn set_enabled(mask: usize, enabled: bool) {
        unsafe { Native::set_enabled(mask, enabled) };
        let external = Native::mask(Cause::External);
        if mask & external != 0 {
            assert_eq!(unsafe { Native::enabled() } & external != 0, enabled);
            if enabled {
                OPENED.store(true, Relaxed);
            } else if OPENED.load(Relaxed) {
                CLOSED.store(true, Relaxed);
            }
        }
    }
    unsafe fn pending() -> usize {
        unsafe { Native::pending() }
    }
    unsafe fn clear_software() {
        unsafe { Native::clear_software() }
    }
    unsafe fn comparison() -> u64 {
        unsafe { Native::comparison() }
    }
    unsafe fn set_comparison(count: u64) {
        unsafe { Native::set_comparison(count) }
    }
}
