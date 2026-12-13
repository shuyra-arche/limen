//! Save the native supervisor continuation before restoring User registers.

use core::{arch::naked_asm, mem::offset_of};
use metal::processor::execution::riscv64::{
    Advance, INTERRUPTS_PREVIOUS, SUPERVISOR_PREVIOUS, UserFrame,
};

use super::continuation::resume_frame;

/// Save the actual supervisor ABI continuation on its own stack, then
/// restore the separately checked User frame. The captured User SP is never
/// the frame-restoration stack or a source of supervisor authority.
#[unsafe(naked)]
pub(super) unsafe extern "C" fn enter(_user: *const UserFrame, _supervisor: *mut UserFrame) {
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

use super::Frame;

unsafe impl metal::processor::execution::NativeUser for Frame {
    fn initial(entry: usize, stack: usize, arguments: [usize; 2]) -> Self {
        let mut registers = [0; 32];
        registers[2] = stack;
        registers[10..12].copy_from_slice(&arguments);
        Self {
            registers,
            pc: entry,
            status: 0,
            extension: 0,
            reserved: 0,
        }
    }
    fn position(&self) -> (usize, usize) {
        (self.pc, self.registers[2])
    }
    fn in_code(&self, code: core::ops::Range<usize>) -> bool {
        self.pc.is_multiple_of(2)
            && code.contains(&self.pc)
            && self.pc.checked_add(4).is_some_and(|end| end <= code.end)
    }
    fn call(&self, cause: usize, _: core::ops::Range<usize>) -> Option<(u64, [u64; 6])> {
        (cause == ECALL).then(|| {
            (
                self.registers[17] as u64,
                core::array::from_fn(|i| self.registers[10 + i] as u64),
            )
        })
    }
    fn reply(&mut self, words: [u64; 3]) {
        for (register, value) in self.registers[10..13].iter_mut().zip(words) {
            *register = value as usize;
        }
    }
}
const ECALL: usize = 8;

impl metal::processor::execution::riscv64::SupervisorUser for Frame {
    fn state(&self) -> usize {
        self.status
    }
    fn reset(&mut self, status: usize) {
        self.status = status
            & !(SUPERVISOR_PREVIOUS | INTERRUPTS_PREVIOUS | metal::memory::mmu::riscv64::SUM);
    }
    fn report(&self) -> (usize, usize, [usize; 2]) {
        (
            self.registers[4],
            self.registers[3],
            [self.registers[10], self.registers[11]],
        )
    }
    fn advance(&mut self, cause: usize) -> Advance {
        if cause != ECALL {
            return Advance::WrongCause;
        }
        let Some(next) = self.pc.checked_add(4) else {
            return Advance::OutOfRange;
        };
        self.pc = next;
        Advance::Advanced
    }
}
