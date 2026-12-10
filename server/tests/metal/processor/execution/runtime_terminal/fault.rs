//! Linked fault site and independent Panic stack for the RV64 terminal fixtures.
use core::arch::naked_asm;
use limen_server::metal::processor::treaty::PanicStack;

#[unsafe(no_mangle)]
pub(crate) static limen_runtime_terminal_panic: PanicStack = PanicStack::new();

#[unsafe(naked)]
pub(crate) unsafe extern "C" fn invalid_stack() -> ! {
    naked_asm!(
        "mv sp, zero",
        ".balign 4",
        ".globl limen_runtime_terminal_fault_pc",
        "limen_runtime_terminal_fault_pc:",
        ".4byte 0",
        "j limen_runtime_terminal_fault_pc",
    );
}
