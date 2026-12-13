//! Native restoration of an authorized supervisor or User frame.

use core::{arch::naked_asm, mem::offset_of};
use metal::processor::{execution::riscv64::EXTENSION_MASK, local::ExtensionWindow};

use super::segment::install_all;

const EXTENSION_WINDOW: usize = ExtensionWindow::EXTENSION_WINDOW;

/// Enter either an ordinary IRQ return or an exclusively owned saved frame.
/// The caller has already restored the original IRQ stack relation.
#[unsafe(naked)]
pub(super) extern "C" fn enter_frame(_frame: *const ()) -> ! {
    naked_asm!(
        // The frame can live on the IRQ or the suspended dispatcher
        // stack. Use the current actual stack for the restore call, not
        // the frame's storage, and restore the original integer s0 last.
        "beqz tp, 3f",
        "ld t0, {resident}(tp)",
        "bnez t0, 3f",
        "mv s0, a0",
        "ld a0, {extension}(s0)",
        "beqz a0, 2f",
        "call {install}",
        "beqz a0, 3f",
        "2: mv a0, s0",
        "tail {resume}",
        "3: unimp",
        "4: j 4b",
        extension = const offset_of!(Frame, extension),
        resident = const EXTENSION_WINDOW,
        install = sym install_all,
        resume = sym resume_frame,
    );
}

/// Return to an exact native capture with the live extension access bits.
/// The first-use trap calls this with its original Window still resident.
#[unsafe(naked)]
pub(super) extern "C" fn resume_frame(_frame: *const ()) -> ! {
    naked_asm!(
        "mv sp, a0",
        "ld t0, {pc}(sp)",
        "csrw sepc, t0",
        "ld t0, {status}(sp)",
        "csrr t1, sstatus",
        "li t2, {extensions}",
        "and t1, t1, t2",
        "not t2, t2",
        "and t0, t0, t2",
        "or t0, t0, t1",
        "csrw sstatus, t0",
        "ld x1, 1*8(sp)",
        "ld x3, 3*8(sp)",
        "ld x4, 4*8(sp)",
        "ld x6, 6*8(sp)",
        "ld x7, 7*8(sp)",
        "ld x8, 8*8(sp)",
        "ld x9, 9*8(sp)",
        "ld x10, 10*8(sp)",
        "ld x11, 11*8(sp)",
        "ld x12, 12*8(sp)",
        "ld x13, 13*8(sp)",
        "ld x14, 14*8(sp)",
        "ld x15, 15*8(sp)",
        "ld x16, 16*8(sp)",
        "ld x17, 17*8(sp)",
        "ld x18, 18*8(sp)",
        "ld x19, 19*8(sp)",
        "ld x20, 20*8(sp)",
        "ld x21, 21*8(sp)",
        "ld x22, 22*8(sp)",
        "ld x23, 23*8(sp)",
        "ld x24, 24*8(sp)",
        "ld x25, 25*8(sp)",
        "ld x26, 26*8(sp)",
        "ld x27, 27*8(sp)",
        "ld x28, 28*8(sp)",
        "ld x29, 29*8(sp)",
        "ld x30, 30*8(sp)",
        "ld x31, 31*8(sp)",
        "ld x5, 5*8(sp)",
        "ld sp, 2*8(sp)",
        "sret",
        status = const offset_of!(Frame, status),
        pc = const offset_of!(Frame, pc),
        extensions = const EXTENSION_MASK,
    );
}

use super::layout::Frame;
