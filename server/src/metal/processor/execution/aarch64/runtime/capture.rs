//! Original native IRQ capture and exact return.

use core::{arch::naked_asm, mem::offset_of, ops::Range};
use metal::processor::entry::arm::terminal::TerminalSet;

use crate::metal::{
    interrupt::treaty::TimerReceipt,
    processor::{
        description::aarch64::status::SavedStatus,
        execution::{
            continuation::Continuation,
            runtime::{Capture, Interrupt, Return},
        },
        executor::local,
        treaty::execution::NativeFrame,
    },
};

use super::super::{
    continuation::{Frame, enter_frame},
    sme::{ENABLED, HAS_ZT0, save_matrix},
    sve::save_predicates,
    terminal,
};

const IRQ_SLOT: usize = 5;

/// The live original EL1 frame.
pub(in crate::metal::processor::execution) struct Native<'frame> {
    frame: &'frame mut Frame,
    returning: &'frame mut Option<Return>,
}

/// Request a single qualified native return, retaining the complete original
/// frame only when the owning execution explicitly permits suspension.
pub(in crate::metal::processor) fn request_return(
    receipt: &mut TimerReceipt<'_>,
    span: &Range<usize>,
    dispatcher: &'static Continuation,
    retain: Option<&'static Continuation>,
) -> bool {
    let interrupt = receipt.interrupt_mut();
    if !interrupt._native.frame.valid_for(span) || interrupt._native.returning.is_some() {
        return false;
    }
    *interrupt._native.returning = Some(Return::new(dispatcher, retain));
    true
}

extern "C" fn dispatch(frame: &mut Frame) -> bool {
    if !SavedStatus::from_bits(frame.state).el1h() {
        return false;
    }
    let Some((processor, runtime)) = local::interrupt_local() else {
        return false;
    };
    let mut returning = None;
    let native = Native {
        frame,
        returning: &mut returning,
    };
    runtime.handle(Capture::Interrupt(Interrupt::new(processor, native)));
    if let Some(returning) = returning {
        unsafe { returning.complete(processor, frame) };
    }
    true
}

#[unsafe(naked)]
#[rustc_align(2048)]
pub(super) unsafe extern "C" fn vectors() -> ! {
    naked_asm!(
        ".set slot, 0",
        ".rept 16",
        ".if slot == {irq}",
        "b {capture}",
        ".else",
        // Keep the original slot and let that vector read its syndrome.
        "mov x0, #slot",
        "adrp x16, {terminal}",
        "add x16, x16, :lo12:{terminal}",
        "ldr x16, [x16, #{accept}]",
        "br x16",
        ".endif",
        ".balign 128",
        ".set slot, slot + 1",
        ".endr",
        irq = const IRQ_SLOT,
        capture = sym capture,
        terminal = sym terminal::LIMEN_ARM_TERMINAL,
        accept = const TerminalSet::ACCEPT,
    );
}

#[unsafe(naked)]
unsafe extern "C" fn capture() -> ! {
    naked_asm!(
        ".arch_extension sve",
        ".arch_extension sme",
        // The hardware masks exceptions before the first instruction. Other
        // vector slots cannot reenter this frame. SP_EL1 is left untouched.
        "msr SPSel, #0",
        "sub sp, sp, #{size}",
        "stp x0, x1, [sp]",
        "mrs x0, ELR_EL1",
        "mrs x1, SPSR_EL1",
        "stp x0, x1, [sp, #{pc}]",
        "msr SPSel, #1",
        "mov x0, sp",
        "msr SPSel, #0",
        "str x0, [sp, #{stack}]",
        "stp x2, x3, [sp, #16]",
        "stp x4, x5, [sp, #32]",
        "stp x6, x7, [sp, #48]",
        "stp x8, x9, [sp, #64]",
        "stp x10, x11, [sp, #80]",
        "stp x12, x13, [sp, #96]",
        "stp x14, x15, [sp, #112]",
        "stp x16, x17, [sp, #128]",
        "stp x18, x19, [sp, #144]",
        "stp x20, x21, [sp, #160]",
        "stp x22, x23, [sp, #176]",
        "stp x24, x25, [sp, #192]",
        "stp x26, x27, [sp, #208]",
        "stp x28, x29, [sp, #224]",
        "str x30, [sp, #240]",
        "mrs x0, FPCR",
        "mrs x1, FPSR",
        "stp x0, x1, [sp, #{fpcr}]",
        "stp q0, q1, [sp, #{simd} + 0]",
        "stp q2, q3, [sp, #{simd} + 32]",
        "stp q4, q5, [sp, #{simd} + 64]",
        "stp q6, q7, [sp, #{simd} + 96]",
        "stp q8, q9, [sp, #{simd} + 128]",
        "stp q10, q11, [sp, #{simd} + 160]",
        "stp q12, q13, [sp, #{simd} + 192]",
        "stp q14, q15, [sp, #{simd} + 224]",
        "stp q16, q17, [sp, #{simd} + 256]",
        "stp q18, q19, [sp, #{simd} + 288]",
        "stp q20, q21, [sp, #{simd} + 320]",
        "stp q22, q23, [sp, #{simd} + 352]",
        "stp q24, q25, [sp, #{simd} + 384]",
        "stp q26, q27, [sp, #{simd} + 416]",
        "stp q28, q29, [sp, #{simd} + 448]",
        "stp q30, q31, [sp, #{simd} + 480]",
        "add x0, sp, #{predicates}",
        "stp xzr, xzr, [x0]",
        "stp xzr, xzr, [x0, #16]",
        "stp xzr, xzr, [x0, #32]",
        "mrs x1, CPACR_EL1",
        "tbz x1, #16, 3f",
        "rdvl x1, #1",
        "cmp x1, #16",
        "b.ne 2f",
        "mov w1, #1",
        "strh w1, [sp, #{scalable}]",
        "bl {save_predicates}",
        "3:",
        "str xzr, [sp, #{streaming}]",
        "mrs x1, CPACR_EL1",
        "tbz x1, #24, 7f",
        "rdsvl x1, #1",
        "cmp x1, #16",
        "b.ne 2f",
        "mrs x1, S3_3_C4_C2_2",
        "orr x1, x1, #{enabled}",
        "mrs x2, S3_0_C0_C4_5",
        "ubfx x2, x2, #56, #4",
        "cbz x2, 6f",
        "orr x1, x1, #{zt0}",
        "6: str x1, [sp, #{streaming}]",
        "tbz x1, #1, 8f",
        "add x0, sp, #{matrix}",
        "bl {save_matrix}",
        // The ordinary handler never executes in the original streaming
        // context or with access to the original ZA/T0 contents.
        "8: smstop",
        "isb",
        "7:",
        "mov x0, sp",
        "bl {dispatch}",
        "cbz w0, 2f",
        // Reestablish the original IRQ stack relation with all exceptions
        // masked before entering the shared, call-free frame restore.
        "mov x0, sp",
        "add sp, sp, #{size}",
        "msr SPSel, #1",
        "b {enter_frame}",
        "2: add sp, sp, #{size}",
        "msr SPSel, #1",
        "mov x0, #{irq}",
        "adrp x16, {terminal}",
        "add x16, x16, :lo12:{terminal}",
        "ldr x16, [x16, #{accept}]",
        "br x16",
        size = const size_of::<Frame>(),
        pc = const offset_of!(Frame, pc),
        stack = const offset_of!(Frame, stack),
        fpcr = const offset_of!(Frame, fpcr),
        simd = const offset_of!(Frame, simd),
        predicates = const offset_of!(Frame, predicates),
        scalable = const offset_of!(Frame, scalable),
        save_predicates = sym save_predicates,
        save_matrix = sym save_matrix,
        enabled = const ENABLED,
        zt0 = const HAS_ZT0,
        streaming = const offset_of!(Frame, streaming),
        matrix = const offset_of!(Frame, matrix),
        irq = const IRQ_SLOT,
        dispatch = sym dispatch,
        enter_frame = sym enter_frame,
        terminal = sym terminal::LIMEN_ARM_TERMINAL,
        accept = const TerminalSet::ACCEPT,
    );
}
