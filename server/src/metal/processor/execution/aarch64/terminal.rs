use crate::metal::processor::execution::terminal::trap as diagnostic;
use crate::metal::processor::description::aarch64::status;
use core::arch::{asm, naked_asm};

#[unsafe(naked)]
#[rustc_align(2048)]
pub(in crate::metal) unsafe extern "C" fn vectors() -> ! {
    naked_asm!(
        ".set slot, 0",
        ".rept 16",
        "mov x0, #slot",
        "b {accept}",
        ".balign 128",
        ".set slot, slot + 1",
        ".endr",
        accept = sym accept,
    );
}

/// Enter the original terminal stack with the hardware vector slot in x0.
#[unsafe(naked)]
pub(in crate::metal) unsafe extern "C" fn accept() -> ! {
    naked_asm!(
        "msr daifset, #{exceptions}",
        "adrp x2, {top}",
        "add x2, x2, :lo12:{top}",
        "3: ldaxr x3, [x2]",
        "cbz x3, 4f",
        "stxr w4, xzr, [x2]",
        "cbnz w4, 3b",
        "mov x1, sp",
        "mov sp, x3",
        "b {capture}",
        "4: wfe",
        "b 4b",
        exceptions = const status::ALL_EXCEPTIONS,
        top = sym diagnostic::TOP,
        capture = sym capture,
    );
}

extern "C" fn capture(slot: usize, old_sp_el1: usize) -> ! {
    let pc;
    unsafe { asm!("mrs {}, elr_el1", out(reg) pc, options(nomem, nostack)) };
    let stack = if slot / 4 == 1 {
        old_sp_el1
    } else {
        let sp_el0;
        unsafe { asm!("mrs {}, sp_el0", out(reg) sp_el0, options(nomem, nostack)) };
        sp_el0
    };

    // Only synchronous exceptions and SError supply an applicable syndrome.
    let mut status = 0;
    let mut value = 0;
    if matches!(slot % 4, 0 | 3) {
        unsafe { asm!("mrs {}, esr_el1", out(reg) status, options(nomem, nostack)) };
        let exception_class = status >> 26 & 0x3f;
        if matches!(exception_class, 0x20 | 0x21 | 0x24 | 0x25) && status & (1 << 10) == 0 {
            unsafe { asm!("mrs {}, far_el1", out(reg) value, options(nomem, nostack)) };
        }
    }
    diagnostic::Trap {
        cause: slot,
        pc,
        value,
        stack,
        status,
    }
    .report()
}

/// Park this processor when the supplied platform reset is absent or returns.
pub(in crate::metal::processor::execution) fn park() -> ! {
    loop {
        unsafe { asm!("wfe", options(nomem, nostack)) };
    }
}
