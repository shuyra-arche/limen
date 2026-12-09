//! RV64 cooperative continuation transfer within the supervisor address space.

use core::{arch::global_asm, mem::offset_of};

use crate::metal::{interrupt::riscv64::internal::supervisor, processor::executor::local};

use super::{continuation::Saved, profile};

#[cfg(any(target_feature = "v", target_feature = "zve32x"))]
compile_error!("cooperative RV64 requires ordinary code generation without vector instructions");

/// The native integer-only switch is valid in the verified Bare environment.
pub(in crate::metal::processor::execution) fn ready() -> bool {
    profile::ready()
        // The switch keeps SIE masked. An individually enabled source needs
        // the verified, permanent runtime entry to receive it on either side.
        && (supervisor::all_masked()
            || local::ordinary_local()
                .and_then(|local| local.runtime())
                .is_some_and(|runtime| runtime.covers_enabled()))
}

/// A fixed-local supervisor Unit may switch stacks in its original
/// confirmed working tree. IRQ-driven entry and terminal stack coverage
/// retain their separate admission, so every individual source stays masked.
pub(in crate::metal::processor::execution) fn ready_in(
    context: crate::metal::memory::mmu::treaty::Context,
) -> bool {
    context.is_current()
        && profile::integer(crate::metal::processor::executor::riscv64::entry::status())
        && supervisor::all_masked()
}

/// The caller must separately check the installed timer receiver and its
/// actual comparator coverage. This only admits the exact rooted save
/// shape; it does not relax the all-masked ordinary cooperative gate.
pub(in crate::metal::processor::execution) fn rooted_stop_floor(
    context: crate::metal::memory::mmu::treaty::Context,
) -> bool {
    context.root().is_some()
        && context.is_current()
        && profile::integer(crate::metal::processor::executor::riscv64::entry::status())
}

global_asm!(
    r#"
.section .text.execution,"ax"
.balign 4
.globl limen_switch_context
.type limen_switch_context, @function
limen_switch_context:
    sd ra, {resume}(a0)
    sd sp, {stack}(a0)
    sd s0, {preserved}+0(a0)
    sd s1, {preserved}+8(a0)
    sd s2, {preserved}+16(a0)
    sd s3, {preserved}+24(a0)
    sd s4, {preserved}+32(a0)
    sd s5, {preserved}+40(a0)
    sd s6, {preserved}+48(a0)
    sd s7, {preserved}+56(a0)
    sd s8, {preserved}+64(a0)
    sd s9, {preserved}+72(a0)
    sd s10, {preserved}+80(a0)
    sd s11, {preserved}+88(a0)

    ld ra, {resume}(a1)
    ld sp, {stack}(a1)
    ld s0, {preserved}+0(a1)
    ld s1, {preserved}+8(a1)
    ld s2, {preserved}+16(a1)
    ld s3, {preserved}+24(a1)
    ld s4, {preserved}+32(a1)
    ld s5, {preserved}+40(a1)
    ld s6, {preserved}+48(a1)
    ld s7, {preserved}+56(a1)
    ld s8, {preserved}+64(a1)
    ld s9, {preserved}+72(a1)
    ld s10, {preserved}+80(a1)
    ld s11, {preserved}+88(a1)
    mv a0, a2
    ret
.size limen_switch_context, .-limen_switch_context
"#,
    resume = const offset_of!(Saved, resume),
    stack = const offset_of!(Saved, stack),
    preserved = const offset_of!(Saved, preserved),
);

unsafe extern "C" {
    fn limen_switch_context(outgoing: *mut Saved, incoming: *const Saved, argument: *const ());
}

/// The real psABI call boundary; gp and tp remain Hart-local.
pub(super) unsafe fn switch(outgoing: *mut Saved, incoming: *const Saved, argument: *const ()) {
    unsafe { limen_switch_context(outgoing, incoming, argument) };
}

/// Enter the resident dispatcher with this target's existing kernel ABI.
#[unsafe(naked)]
pub(super) unsafe extern "C" fn start_stack(
    stack: usize,
    entry: extern "C" fn(*const ()) -> !,
    argument: *const (),
) -> ! {
    core::arch::naked_asm!("mv sp, a0", "mv a0, a2", "li ra, 0", "jr a1");
}
