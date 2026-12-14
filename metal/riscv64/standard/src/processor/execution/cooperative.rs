//! The native psABI preserves the ordinary continuation.

use super::layout::Saved;
use core::{arch::global_asm, mem::offset_of};
use metal::processor::execution::{NativeSwitch, riscv64::Entry};

#[cfg(any(target_feature = "v", target_feature = "zve32x"))]
compile_error!("cooperative RV64 requires ordinary code generation without vector instructions");

global_asm!(
    r#"
.section .text.execution,"ax"
.macro limen_saved op, area
    \op ra, {resume}(\area)
    \op sp, {stack}(\area)
    .irp i,0,1,2,3,4,5,6,7,8,9,10,11
        \op s\i, {preserved}+{word}*\i(\area)
    .endr
.endm

.balign 4
.globl limen_switch_context
.type limen_switch_context, @function
limen_switch_context:
    limen_saved sd, a0
    limen_saved ld, a1
    .purgem limen_saved
    mv a0, a2
    ret
.size limen_switch_context, .-limen_switch_context
"#,
    word = const size_of::<usize>(),
    resume = const offset_of!(Saved, resume),
    stack = const offset_of!(Saved, stack),
    preserved = const offset_of!(Saved, preserved),
);

unsafe extern "C" {
    fn limen_switch_context(outgoing: *mut Saved, incoming: *const Saved, argument: *const ());
}

unsafe impl NativeSwitch for Saved {
    const PAIRED_CONTEXT: bool = true;
    const FUNDED_PEER: bool = true;

    fn initial(stack: usize, entry: Entry) -> Self {
        Self::from_entry(stack, entry)
    }

    /// The real psABI call boundary. GP and TP remain Hart-local.
    unsafe fn switch(outgoing: *mut Self, incoming: *const Self, argument: *const ()) {
        unsafe { limen_switch_context(outgoing, incoming, argument) }
    }

    unsafe fn start_stack(stack: usize, entry: Entry, argument: *const ()) -> ! {
        unsafe { start_stack(stack, entry, argument) }
    }
}

/// Enter the resident dispatcher with this target's existing kernel ABI.
#[unsafe(naked)]
unsafe extern "C" fn start_stack(
    stack: usize,
    entry: extern "C" fn(*const ()) -> !,
    argument: *const (),
) -> ! {
    core::arch::naked_asm!("mv sp, a0", "mv a0, a2", "li ra, 0", "jr a1");
}
