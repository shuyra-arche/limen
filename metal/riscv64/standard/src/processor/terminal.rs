//! An early supervisor exception reads only the Image's terminal selection.

use core::arch::{asm, naked_asm};
use metal::processor::entry::riscv64::{LocalPanic, Observation, Terminal, TerminalSet, Vector};

unsafe extern "Rust" {
    pub(super) static LIMEN_RISCV_TERMINAL: TerminalSet;
}

pub struct SupervisorTerminal;

unsafe impl Terminal for SupervisorTerminal {
    const VECTOR: Vector = trap;
    const LOCAL_PANIC: LocalPanic = panic_capture;

    fn park() -> ! {
        loop {
            unsafe { asm!("wfi", options(nomem, nostack)) };
        }
    }
}

#[unsafe(naked)]
#[rustc_align(4)]
#[unsafe(export_name = "limen_rv64_terminal_vector")]
unsafe extern "C" fn trap() -> ! {
    naked_asm!(
        // This vector remains usable before gp and sscratch are established.
        ".option push",
        ".option norelax",
        "lla t0, {terminal}",
        ".option pop",
        "ld t0, {top}(t0)",
        "amoswap.d.aq t0, zero, (t0)",
        "beqz t0, 2f",
        "mv a0, sp",
        "mv sp, t0",
        ".option push",
        ".option norelax",
        "la gp, __global_pointer$",
        ".option pop",
        "tail {capture}",
        "2: wfi",
        "j 2b",
        terminal = sym LIMEN_RISCV_TERMINAL,
        top = const TerminalSet::STACK_TOP,
        capture = sym capture,
    );
}

#[unsafe(export_name = "limen_rv64_terminal_capture")]
extern "C" fn capture(stack: usize) -> ! {
    unsafe { LIMEN_RISCV_TERMINAL.report(observe(stack), None) }
}

unsafe extern "C" fn panic_capture(stack: usize) -> ! {
    let panic_sp: usize;
    unsafe { asm!("mv {}, sp", out(reg) panic_sp, options(nomem, nostack)) };
    unsafe { LIMEN_RISCV_TERMINAL.report(observe(stack), Some(panic_sp)) }
}

fn observe(stack: usize) -> Observation {
    let (cause, pc, value, status);
    unsafe {
        asm!(
            "csrr {}, scause", "csrr {}, sepc", "csrr {}, stval", "csrr {}, sstatus",
            out(reg) cause, out(reg) pc, out(reg) value, out(reg) status, options(nomem, nostack),
        )
    }
    Observation {
        cause,
        pc,
        value,
        stack,
        status,
    }
}
