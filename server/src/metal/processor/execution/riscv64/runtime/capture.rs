//! Original native IRQ capture and exact return.

use core::{arch::naked_asm, mem::offset_of, ops::Range};
use metal::processor::entry::riscv64::TerminalSet;

use crate::metal::{
    interrupt::{riscv64::internal::supervisor::Cause, treaty::TimerReceipt},
    processor::{
        description::riscv64::status::{EXTENSION_MASK, SUPERVISOR_PREVIOUS, Status},
        execution::{
            continuation::Continuation,
            runtime::{Capture, Interrupt, PageFault, Return},
        },
        executor::{local, riscv64::local::EXTENSION_WINDOW},
    },
};

use super::super::{
    continuation::{Frame, enter_frame, resume_frame},
    extension::{IRQ_END, IRQ_START, Segment, first_use, preserve_all},
    profile,
    terminal::LIMEN_RISCV_TERMINAL,
};

const INTERRUPT: usize = 1 << (usize::BITS - 1);
const SOFTWARE_CAUSE: usize = INTERRUPT | 1;
const TIMER_CAUSE: usize = INTERRUPT | 5;
pub(super) const EXTERNAL_CAUSE: usize = INTERRUPT | 9;
const ILLEGAL_INSTRUCTION: usize = 2;

/// The original live supervisor frame, cause and local return position.
pub(in crate::metal::processor::execution) struct Native<'frame> {
    cause: Cause,
    frame: &'frame mut Frame,
    returning: &'frame mut Option<Return>,
}

impl Interrupt<'_> {
    /// Observe the original supervisor cause; this grants no reception right.
    pub fn cause(&self) -> Cause {
        self._native.cause
    }

    /// Run an independent native scratch segment within this live handler.
    ///
    /// # Safety
    /// The eager segment belongs exclusively to this handler. Its complete
    /// scratch image and calls fit the remaining IRQ stack. The body keeps
    /// interrupts masked and does not pause, fault, or unwind.
    pub unsafe fn run_segment(&mut self, segment: &mut Segment<'_>) -> Option<usize> {
        let (processor, _) = local::interrupt_local()?;
        if processor != self.processor() {
            return None;
        }
        unsafe { segment.run_interrupt(processor) }
    }
}

/// Consume the accepted capture to request one native return redirection.
/// The original occupancy and stop permission are checked by Execution.
pub(in crate::metal::processor) fn request_return(
    receipt: &mut TimerReceipt<'_>,
    span: &Range<usize>,
    dispatcher: &'static Continuation,
    retain: Option<&'static Continuation>,
) -> bool {
    let interrupt = receipt.interrupt_mut();
    interrupt.cause() == Cause::Timer && select_return(interrupt, span, dispatcher, retain)
}

/// Only the software-line receiver can acknowledge the original capture.
/// The dispatcher independently verifies the exact running occupancy.
pub(in crate::metal::processor::execution) fn request_ipi_return(
    mut interrupt: Interrupt<'_>,
    span: &Range<usize>,
    dispatcher: &'static Continuation,
) -> bool {
    interrupt.cause() == Cause::Software && select_return(&mut interrupt, span, dispatcher, None)
}

fn select_return(
    interrupt: &mut Interrupt<'_>,
    span: &Range<usize>,
    dispatcher: &'static Continuation,
    retain: Option<&'static Continuation>,
) -> bool {
    if !span.contains(&interrupt._native.frame.pc) || interrupt._native.returning.is_some() {
        return false;
    }
    *interrupt._native.returning = Some(Return::new(dispatcher, retain));
    true
}

extern "C" fn dispatch(frame: &mut Frame, cause: usize) -> bool {
    let status = Status::from_bits(frame.status);
    if !status.previous_supervisor() || !profile::integer(status) {
        return false;
    }
    let Some((processor, runtime)) = local::interrupt_local() else {
        return false;
    };
    let mut returning = None;
    if let Some(fault) = super::fault::from_scause(cause) {
        let (address, satp): (usize, u64);
        unsafe {
            core::arch::asm!("csrr {}, stval","csrr {}, satp",out(reg) address,out(reg) satp,options(nomem,nostack));
        }
        runtime.handle(
            PageFault::capture(processor, fault, address, satp, frame, &mut returning).into(),
        );
        let Some(returning) = returning else {
            return false;
        };
        unsafe { returning.complete(processor, frame) };
        return true;
    }
    let cause = match cause {
        SOFTWARE_CAUSE if runtime.material.sources.software() => Cause::Software,
        TIMER_CAUSE if runtime.material.sources.timer() => Cause::Timer,
        EXTERNAL_CAUSE if runtime.material.sources.external() => Cause::External,
        _ => return false,
    };
    let native = Native {
        cause,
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
        "call {dispatch}",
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
        "call {capture_user}",
        "beqz a0, 3f",
        "addi t0, sp, {size}",
        "csrw sscratch, t0",
        "tail {resume_frame}",
        // Only this complete, supervisor-owned illegal-instruction capture
        // with no registered extension Window tries the local Panic stack.
        // Keep sscratch busy. A fault during selection or diagnosis must
        // still enter the system Emergency path rather than reset this stack.
        "20: call {panic_stack}",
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
        "j 5f",
        "4: csrrw sp, sscratch, zero",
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
        dispatch = sym dispatch,
        capture_user = sym super::user::capture,
        panic_stack = sym super::panic_stack::select,
        local_panic = const TerminalSet::LOCAL_PANIC,
        enter_frame = sym enter_frame,
        resume_frame = sym resume_frame,
        terminal = sym LIMEN_RISCV_TERMINAL,
        vector = const TerminalSet::VECTOR,
    );
}
