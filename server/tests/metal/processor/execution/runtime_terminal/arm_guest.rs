//! Observe early and installed EL1 vectors with an unusable interrupted SP.

use core::{
    arch::{asm, naked_asm},
    fmt::Write,
};
use limen_server::{
    entry::hook::Binding,
    metal::{platform::boot::treaty::console, processor::treaty::RuntimeTrap},
};

static HOOK: Binding<()> = Binding::new((), |_, _| panic!("unexpected ordinary IRQ"));
static RUNTIME: RuntimeTrap = RuntimeTrap::new(HOOK.entry());

unsafe extern "C" {
    static limen_arm_terminal_fault_pc: u8;
}

fn vector() -> usize {
    let address;
    unsafe { asm!("mrs {}, VBAR_EL1", out(reg) address, options(nostack, nomem)) };
    address
}

pub(crate) fn check(use_sp_el0: bool, install: bool) -> ! {
    let early = vector();
    assert!(early.is_multiple_of(2048));
    if install {
        unsafe { RUNTIME.install() }.unwrap();
        let installed = vector();
        assert_ne!(installed, early);
        assert!(installed.is_multiple_of(2048));
    }
    let pc = (&raw const limen_arm_terminal_fault_pc).addr();
    writeln!(
        console().unwrap(),
        "EXPECT Limen EL1 terminal: pc={pc:#x} stack=0x0"
    )
    .unwrap();
    unsafe { fault(use_sp_el0) }
}

#[unsafe(naked)]
unsafe extern "C" fn fault(_use_sp_el0: bool) -> ! {
    naked_asm!(
        "cbz w0, 2f",
        "msr SPSel, #0",
        "2:",
        "mov x9, xzr",
        "mov sp, x9",
        ".globl limen_arm_terminal_fault_pc",
        "limen_arm_terminal_fault_pc:",
        "udf #0",
        "b limen_arm_terminal_fault_pc",
    );
}
