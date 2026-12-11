//! Native restoration of an original or retained IRQ frame.

use core::{arch::naked_asm, mem::offset_of};
use metal::processor::execution::arm::Frame;

use super::{sme::restore_matrix, sve::restore_predicates};

/// Restore either the original IRQ frame or a retained asynchronous frame.
/// Both paths enter with the permanent SP_EL0 relation restored and EL1h
/// stack selection. Do not touch the frame's memory after restoring X0.
#[unsafe(naked)]
pub(super) unsafe extern "C" fn enter_frame(_frame: *const ()) -> ! {
    naked_asm!(
        ".arch_extension sme",
        "ldr x2, [x0, #{streaming}]",
        "tbz x2, #2, 4f",
        // Changing streaming mode can clear the overlapping vector
        // register file. Establish SVCR before restoring any registers.
        "and x1, x2, #3",
        "msr S3_3_C4_C2_2, x1",
        "isb",
        "tbz x2, #1, 4f",
        "add x1, x0, #{matrix}",
        "bl {restore_matrix}",
        "4:",
        "ldp x1, x2, [x0, #{pc}]",
        "msr ELR_EL1, x1",
        "msr SPSR_EL1, x2",
        "ldp x1, x2, [x0, #{fpcr}]",
        "msr FPCR, x1",
        "msr FPSR, x2",
        "ldp q0, q1, [x0, #{simd} + 0]",
        "ldp q2, q3, [x0, #{simd} + 32]",
        "ldp q4, q5, [x0, #{simd} + 64]",
        "ldp q6, q7, [x0, #{simd} + 96]",
        "ldp q8, q9, [x0, #{simd} + 128]",
        "ldp q10, q11, [x0, #{simd} + 160]",
        "ldp q12, q13, [x0, #{simd} + 192]",
        "ldp q14, q15, [x0, #{simd} + 224]",
        "ldp q16, q17, [x0, #{simd} + 256]",
        "ldp q18, q19, [x0, #{simd} + 288]",
        "ldp q20, q21, [x0, #{simd} + 320]",
        "ldp q22, q23, [x0, #{simd} + 352]",
        "ldp q24, q25, [x0, #{simd} + 384]",
        "ldp q26, q27, [x0, #{simd} + 416]",
        "ldp q28, q29, [x0, #{simd} + 448]",
        "ldp q30, q31, [x0, #{simd} + 480]",
        "ldrh w1, [x0, #{scalable}]",
        "cbz w1, 2f",
        "add x1, x0, #{predicates}",
        "bl {restore_predicates}",
        "2:",
        "ldr x1, [x0, #{stack}]",
        "mov sp, x1",
        "ldp x2, x3, [x0, #16]",
        "ldp x4, x5, [x0, #32]",
        "ldp x6, x7, [x0, #48]",
        "ldp x8, x9, [x0, #64]",
        "ldp x10, x11, [x0, #80]",
        "ldp x12, x13, [x0, #96]",
        "ldp x14, x15, [x0, #112]",
        "ldp x16, x17, [x0, #128]",
        "ldp x18, x19, [x0, #144]",
        "ldp x20, x21, [x0, #160]",
        "ldp x22, x23, [x0, #176]",
        "ldp x24, x25, [x0, #192]",
        "ldp x26, x27, [x0, #208]",
        "ldp x28, x29, [x0, #224]",
        "ldr x30, [x0, #240]",
        "ldr x1, [x0, #8]",
        "ldr x0, [x0]",
        "eret",
        pc = const offset_of!(Frame, pc),
        stack = const offset_of!(Frame, stack),
        fpcr = const offset_of!(Frame, fpcr),
        simd = const offset_of!(Frame, simd),
        predicates = const offset_of!(Frame, predicates),
        scalable = const offset_of!(Frame, scalable),
        restore_predicates = sym restore_predicates,
        restore_matrix = sym restore_matrix,
        streaming = const offset_of!(Frame, streaming),
        matrix = const offset_of!(Frame, matrix),
    );
}
