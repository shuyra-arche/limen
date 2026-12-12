//! SBI register transport on the current hart.

use core::arch::asm;

pub struct SupervisorEcall;

use crate::sbi::{
    self, DEBUG_CONSOLE, HART_STATE_MANAGEMENT, INTER_PROCESSOR_INTERRUPT, SYSTEM_RESET, TIMER,
};
use metal::firmware::{
    sbi::{Availability, Extensions, HartState, Transport},
    treaty::sbi::ProbeError,
};

fn base(function: usize, extension: usize) -> (isize, usize) {
    unsafe { sbi_call(0x10, function, extension, 0, 0) }
}

fn result(error: isize) -> Result<(), isize> {
    if error == 0 { Ok(()) } else { Err(error) }
}

// Each operation executes the original SBI call in the admitted environment.
unsafe impl Transport for SupervisorEcall {
    unsafe fn extensions() -> Extensions {
        sbi::extensions(base)
    }
    unsafe fn services() -> Result<Availability, ProbeError> {
        sbi::services(base)
    }
    unsafe fn write_byte(byte: u8) -> bool {
        unsafe { sbi_call(DEBUG_CONSOLE, 2, usize::from(byte), 0, 0).0 == 0 }
    }
    unsafe fn reset(success: bool) {
        let _ = unsafe { sbi_call(SYSTEM_RESET, 0, 0, usize::from(!success), 0) };
    }
    unsafe fn state(hart: usize) -> Result<HartState, isize> {
        match unsafe { sbi_call(HART_STATE_MANAGEMENT, 2, hart, 0, 0) } {
            (0, 0) => Ok(HartState::Started),
            (0, 1) => Ok(HartState::Stopped),
            (0, _) => Ok(HartState::Other),
            (error, _) => Err(error),
        }
    }
    unsafe fn start(hart: usize, address: usize, opaque: usize) -> Result<(), isize> {
        result(unsafe { sbi_call(HART_STATE_MANAGEMENT, 0, hart, address, opaque).0 })
    }
    unsafe fn stop() -> isize {
        unsafe { sbi_call(HART_STATE_MANAGEMENT, 1, 0, 0, 0).0 }
    }
    unsafe fn set_timer(count: u64) -> Result<(), isize> {
        result(unsafe { sbi_call(TIMER, 0, count as usize, 0, 0).0 })
    }
    unsafe fn send(hart: usize) -> Result<(), isize> {
        // Publish the issue record before any device I/O used for delivery.
        unsafe { asm!("fence rw, iorw", options(nostack)) };
        result(unsafe { sbi_call(INTER_PROCESSOR_INTERRUPT, 0, 1, hart, 0).0 })
    }
}

/// Call the SBI extension of the executing hart.
///
/// # Safety
/// The caller is in an admitted SBI execution environment and meets the
/// selected extension's input, memory and lifetime requirements.
#[inline]
pub unsafe fn sbi_call(
    extension: usize,
    function: usize,
    first: usize,
    second: usize,
    third: usize,
) -> (isize, usize) {
    let (error, value);
    unsafe {
        asm!(
            "ecall",
            inlateout("a0") first => error,
            inlateout("a1") second => value,
            in("a2") third,
            in("a6") function,
            in("a7") extension,
            options(nostack),
        );
    }
    (error, value)
}
