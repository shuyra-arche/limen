//! SBI register transport on the current hart.

use core::arch::asm;

pub struct SupervisorEcall;

// The native ECALL preserves the firmware calling convention and status pair.
unsafe impl metal::firmware::sbi::Transport for SupervisorEcall {
    fn order_ipi() {
        unsafe { asm!("fence rw, iorw", options(nostack)) };
    }

    unsafe fn invoke(
        extension: usize,
        function: usize,
        first: usize,
        second: usize,
        third: usize,
    ) -> (isize, usize) {
        unsafe { sbi_call(extension, function, first, second, third) }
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
