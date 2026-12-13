//! Save the native supervisor continuation before restoring User registers.

use core::{arch::naked_asm, mem::offset_of};
use metal::processor::execution::riscv64::{
    INTERRUPTS_PREVIOUS, SUPERVISOR_PREVIOUS, UserFrame as Frame,
};

use super::continuation::resume_frame;

/// Save the actual supervisor ABI continuation on its own stack, then
/// restore the separately checked User frame. The captured User SP is never
/// the frame-restoration stack or a source of supervisor authority.
#[unsafe(naked)]
pub(super) unsafe extern "C" fn enter(_user: *const Frame, _supervisor: *mut Frame) {
    naked_asm!(
        "sd ra, 1*8(a1)",
        "sd sp, 2*8(a1)",
        "sd gp, 3*8(a1)",
        "sd tp, 4*8(a1)",
        "sd s0, 8*8(a1)",
        "sd s1, 9*8(a1)",
        "sd s2, 18*8(a1)",
        "sd s3, 19*8(a1)",
        "sd s4, 20*8(a1)",
        "sd s5, 21*8(a1)",
        "sd s6, 22*8(a1)",
        "sd s7, 23*8(a1)",
        "sd s8, 24*8(a1)",
        "sd s9, 25*8(a1)",
        "sd s10, 26*8(a1)",
        "sd s11, 27*8(a1)",
        "sd ra, {pc}(a1)",
        "csrr t0, sstatus",
        "ori t0, t0, {supervisor}",
        "andi t0, t0, {interrupts_off}",
        "sd t0, {status}(a1)",
        "tail {resume}",
        pc = const offset_of!(Frame, pc),
        status = const offset_of!(Frame, status),
        supervisor = const SUPERVISOR_PREVIOUS,
        interrupts_off = const !(INTERRUPTS_PREVIOUS as isize),
        resume = sym resume_frame,
    )
}
