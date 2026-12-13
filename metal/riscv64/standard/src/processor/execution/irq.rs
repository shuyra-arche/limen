//! Native supervisor IRQ capture before any ordinary-language dispatch.

use super::component::layout::Window;
use core::{arch::naked_asm, mem::offset_of};
use metal::processor::{
    entry::riscv64::TerminalSet,
    execution::riscv64::{EXTENSION_MASK, ExecutionSet, SUPERVISOR_PREVIOUS},
    local::ExtensionWindow,
};

use super::{
    LIMEN_RISCV_EXECUTION,
    continuation::{enter_frame, resume_frame},
    segment::{first_use, preserve_all},
};
use crate::processor::terminal::LIMEN_RISCV_TERMINAL;

const ILLEGAL_INSTRUCTION: usize = 2;
const EXTENSION_WINDOW: usize = ExtensionWindow::EXTENSION_WINDOW;
const IRQ_START: usize = offset_of!(Window, irq_start);
const IRQ_END: usize = offset_of!(Window, irq_end);

#[unsafe(naked)]
#[rustc_align(4)]
pub(super) unsafe extern "C" fn vector() -> ! {
    naked_asm!(
        // Before stores can occur, sp names either the admitted mapped stack or
        // zero. The short swap/store prefix uses no recoverable instructions.
        "csrrw sp, sscratch, sp",
        "beqz sp, 4f",
        "addi sp, sp, -{size}",
        "sd t0, 5*8(sp)",
        "csrrw t0, sscratch, zero",
        "sd t0, 2*8(sp)",
        "sd zero, 0(sp)",
        // The status and PC are saved before dispatch. An unsupported trap
        // uses the independent terminal path and never returns through here.
        "sd x1, 1*8(sp)",
        "sd x3, 3*8(sp)",
        "sd x4, 4*8(sp)",
        "sd x6, 6*8(sp)",
        "sd x7, 7*8(sp)",
        "sd x8, 8*8(sp)",
        "sd x9, 9*8(sp)",
        "sd x10, 10*8(sp)",
        "sd x11, 11*8(sp)",
        "sd x12, 12*8(sp)",
        "sd x13, 13*8(sp)",
        "sd x14, 14*8(sp)",
        "sd x15, 15*8(sp)",
        "sd x16, 16*8(sp)",
        "sd x17, 17*8(sp)",
        "sd x18, 18*8(sp)",
        "sd x19, 19*8(sp)",
        "sd x20, 20*8(sp)",
        "sd x21, 21*8(sp)",
        "sd x22, 22*8(sp)",
        "sd x23, 23*8(sp)",
        "sd x24, 24*8(sp)",
        "sd x25, 25*8(sp)",
        "sd x26, 26*8(sp)",
        "sd x27, 27*8(sp)",
        "sd x28, 28*8(sp)",
        "sd x29, 29*8(sp)",
        "sd x30, 30*8(sp)",
        "sd x31, 31*8(sp)",
        "csrr t0, sstatus",
        "sd t0, {status}(sp)",
        "csrr t1, sepc",
        "sd t1, {pc}(sp)",
        // Only an actual admitted local Window may account for live
        // extensions. Save through native code before any Rust handler.
        "sd zero, {extension}(sp)",
        "sd zero, {reserved}(sp)",
        // Both origins recover the original resident from admitted storage.
        // User TP and GP are captured data, including if they are zero.
        "ld tp, {size}(sp)",
        "beqz tp, 3f",
        "andi t0, t0, {supervisor}",
        "beqz t0, 8f",
        "ld t0, 4*8(sp)",
        "bne tp, t0, 3f",
        "ld a0, {window}(tp)",
        "csrr a1, scause",
        // Page faults save the same complete native state as interrupts.
        // Only illegal-instruction first-use may resume its own frame here.
        "bltz a1, 9f",
        "li t0, {illegal}",
        "beq a1, t0, 7f",
        "li t0, 12",
        "beq a1, t0, 9f",
        "li t0, 13",
        "beq a1, t0, 9f",
        "li t0, 15",
        "bne a1, t0, 3f",
        "9:",
        "ld t0, {status}(sp)",
        "li t1, {extensions}",
        "and t0, t0, t1",
        "beqz a0, 5f",
        // Only a resident window with an explicitly admitted PC may enter
        // an ordinary handler. A masked-only segment has an empty span.
        "ld t0, {pc}(sp)",
        "ld t1, {irq_start}(a0)",
        "bltu t0, t1, 3f",
        "ld t1, {irq_end}(a0)",
        "bgeu t0, t1, 3f",
        "sd a0, {extension}(sp)",
        "call {preserve}",
        // The integer Frame is normalized; its separate Window is now
        // the complete saved extension relation. Restore the real Clean
        // controls from the actual installation, never the old Dirty bits.
        "ld t0, {status}(sp)",
        "li t1, {extensions}",
        "not t1, t1",
        "and t0, t0, t1",
        "sd t0, {status}(sp)",
        "j 6f",
        "5: bnez t0, 3f",
        "6: csrr a1, scause",
        "mv a0, sp",
        call_selected!("dispatch"),
        "beqz a0, 3f",
        "addi t0, sp, {size}",
        "csrw sscratch, t0",
        "mv a0, sp",
        "tail {enter_frame}",
        // Synchronous first use stays in the native frame. Neither the
        // original instruction nor any other extension is re-executed here.
        "7: li t0, {illegal}",
        "bne a1, t0, 3f",
        "beqz a0, 20f",
        "ld a1, {pc}(sp)",
        "call {first_use}",
        "beqz a0, 3f",
        "addi t0, sp, {size}",
        "csrw sscratch, t0",
        "mv a0, sp",
        "tail {resume_frame}",
        // The Rust capture runs with the trusted stack, TP and kernel GP.
        // It returns only to the original supervisor caller, never directly
        // to User or through the native supervisor interruption machinery.
        "8:",
        ".option push",
        ".option norelax",
        "la gp, __global_pointer$",
        ".option pop",
        "mv a0, sp",
        "csrr a1, scause",
        call_selected!("capture_user"),
        "beqz a0, 3f",
        "addi t0, sp, {size}",
        "csrw sscratch, t0",
        "tail {resume_frame}",
        // Only this complete, supervisor-owned illegal-instruction capture
        // with no registered extension Window tries the local Panic stack.
        // Keep sscratch busy. A fault during selection or diagnosis must
        // still enter the system Emergency path rather than reset this stack.
        "20:",
        call_selected!("panic_stack"),
        "beqz a0, 3f",
        "ld a1, 2*8(sp)",
        "mv sp, a0",
        "mv a0, a1",
        ".option push",
        ".option norelax",
        "lla t0, {terminal}",
        ".option pop",
        "ld t0, {local_panic}(t0)",
        "jr t0",
        "3: ld sp, 2*8(sp)",
        // The complete frame restored the resident TP. Never read TP
        // from the nested prefix where it may still be user data.
        "beqz tp, 22f",
        "addi t0,tp,{panic_offset}",
        "li t2,1",
        "21: lr.d.aq t1,(t0)",
        "bleu t1,t2,22f",
        "sc.d t3,t2,(t0)",
        "bnez t3,21b",
        "j 24f",
        "4: csrrw sp, sscratch, zero",
        "22:",
        ".option push",
        ".option norelax",
        "lla t0,{secondary}",
        ".option pop",
        "li t2,1",
        "23: lr.d.aq t1,(t0)",
        "beqz t1,5f",
        "beq t1,t2,25f",
        "sc.d t3,t2,(t0)",
        "bnez t3,23b",
        "24: mv a0,sp",
        "mv sp,t1",
        ".option push",
        ".option norelax",
        "la gp,__global_pointer$",
        "lla t0,{terminal}",
        ".option pop",
        "ld t0,{local_panic}(t0)",
        "jr t0",
        "25: wfi",
        "j 25b",
        "5:",
        ".option push",
        ".option norelax",
        "lla t0, {terminal}",
        ".option pop",
        "ld t0, {vector}(t0)",
        "jr t0",
        size = const size_of::<Frame>(),
        status = const offset_of!(Frame, status),
        pc = const offset_of!(Frame, pc),
        irq_start = const IRQ_START,
        irq_end = const IRQ_END,
        supervisor = const SUPERVISOR_PREVIOUS,
        extension = const offset_of!(Frame, extension),
        reserved = const offset_of!(Frame, reserved),
        window = const EXTENSION_WINDOW,
        extensions = const EXTENSION_MASK,
        illegal = const ILLEGAL_INSTRUCTION,
        preserve = sym preserve_all,
        first_use = sym first_use,
        execution = sym LIMEN_RISCV_EXECUTION,
        dispatch = const ExecutionSet::DISPATCH,
        capture_user = const ExecutionSet::CAPTURE_USER,
        panic_stack = const ExecutionSet::PANIC_STACK,
        local_panic = const TerminalSet::LOCAL_PANIC,
        panic_offset = const metal::processor::treaty::PANIC_OFFSET,
        secondary = sym metal::processor::treaty::SECONDARY,
        enter_frame = sym enter_frame,
        resume_frame = sym resume_frame,
        terminal = sym LIMEN_RISCV_TERMINAL,
        vector = const TerminalSet::VECTOR,
    );
}

use super::layout::Frame;
