//! Stack-independent AArch64 terminal entry and fault readback.

use core::arch::{asm, naked_asm};
use metal::processor::entry::arm::{
    Vectors,
    terminal::{Observation, Terminal, TerminalSet},
};

use super::protection::ALL_EXCEPTIONS;

unsafe extern "Rust" {
    pub(super) static LIMEN_ARM_TERMINAL: TerminalSet;
}

pub struct El1Terminal;

// Every vector reaches the original Image-selected stack claim.
unsafe impl Terminal for El1Terminal {
    const VECTORS: Vectors = vectors;
    const ACCEPT: unsafe extern "C" fn(usize) -> ! = accept;

    fn park() -> ! {
        loop {
            unsafe { asm!("wfe", options(nomem, nostack)) };
        }
    }
}

#[unsafe(naked)]
#[rustc_align(2048)]
unsafe extern "C" fn vectors() -> ! {
    naked_asm!(
        ".set terminal_slot, 0",
        ".rept 16",
        "mov x0, #terminal_slot",
        "b {accept}",
        ".balign 128",
        ".set terminal_slot, terminal_slot + 1",
        ".endr",
        accept = sym accept,
    );
}

#[unsafe(naked)]
unsafe extern "C" fn accept(_slot: usize) -> ! {
    naked_asm!(
        "msr daifset, #{exceptions}",
        "adrp x2, {config}",
        "add x2, x2, :lo12:{config}",
        "ldr x2, [x2, #{top}]",
        "3: ldaxr x3, [x2]",
        "cbz x3, 4f",
        "stxr w4, xzr, [x2]",
        "cbnz w4, 3b",
        "mov x1, sp",
        "mov sp, x3",
        "b {capture}",
        "4: wfe",
        "b 4b",
        exceptions = const ALL_EXCEPTIONS,
        config = sym LIMEN_ARM_TERMINAL,
        top = const TerminalSet::STACK_TOP,
        capture = sym capture,
    );
}

extern "C" fn capture(slot: usize, old_sp_el1: usize) -> ! {
    let pc;
    unsafe { asm!("mrs {}, ELR_EL1", out(reg) pc, options(nomem, nostack)) };
    let stack = if slot / 4 == 1 {
        old_sp_el1
    } else {
        let sp_el0;
        unsafe { asm!("mrs {}, SP_EL0", out(reg) sp_el0, options(nomem, nostack)) };
        sp_el0
    };

    // Only synchronous exceptions and SError supply an applicable syndrome.
    let mut status = 0;
    let mut value = 0;
    if matches!(slot % 4, 0 | 3) {
        unsafe { asm!("mrs {}, ESR_EL1", out(reg) status, options(nomem, nostack)) };
        let exception_class = status >> 26 & 0x3f;
        if matches!(exception_class, 0x20 | 0x21 | 0x24 | 0x25) && status & (1 << 10) == 0 {
            unsafe { asm!("mrs {}, FAR_EL1", out(reg) value, options(nomem, nostack)) };
        }
    }
    unsafe {
        LIMEN_ARM_TERMINAL.report(Observation {
            slot,
            pc,
            value,
            stack,
            status,
        })
    }
}
