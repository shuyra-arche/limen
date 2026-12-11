//! Bounded EL0 integer steps with a synchronous supervisor return.

use core::{
    arch::{asm, naked_asm},
    mem::offset_of,
};
use metal::processor::entry::arm::terminal::TerminalSet;

use crate::metal::{
    memory::mmu::treaty::Context,
    processor::{execution::runtime::RuntimeTrap, treaty::user::Image},
};

#[repr(C)]
struct Frame {
    registers: [u64; 31],
    stack: usize,
    pc: usize,
    state: u64,
    syndrome: u64,
    thread: u64,
}

pub(in crate::metal::processor) struct User {
    context: Context,
    image: Image,
    frame: Frame,
}

pub(in crate::metal::processor) fn supports(context: Context) -> bool {
    let access: u64;
    unsafe { asm!("mrs {}, CPACR_EL1", out(reg) access, options(nomem, nostack)) };
    const ACTIVE_VECTOR_EXTENSIONS: u64 = (3 << 16) | (3 << 24);
    context.is_current()
        && access & ACTIVE_VECTOR_EXTENSIONS == 0
        && RuntimeTrap::current().is_some_and(RuntimeTrap::stop_ready)
}

impl User {
    pub(in crate::metal::processor) fn new(image: Image, context: Context) -> Option<Self> {
        if !supports(context) || !image.entry.is_multiple_of(4) {
            return None;
        }
        let mut registers = [0; 31];
        registers[..2].copy_from_slice(&[image.arguments as u64, image.argument_count as u64]);
        Some(Self {
            context,
            image,
            frame: Frame {
                registers,
                stack: image.stack,
                pc: image.entry,
                state: 0,
                syndrome: 0,
                thread: 0,
            },
        })
    }

    pub(in crate::metal::processor) unsafe fn step(mut self) -> Option<Self> {
        if !supports(self.context) || !self.in_code(self.frame.pc) {
            return None;
        }
        unsafe { enter(&mut self.frame) };
        Some(self)
    }

    pub(in crate::metal::processor) fn pc(&self) -> u64 {
        self.frame.pc as u64
    }

    pub(in crate::metal::processor) fn call(&self) -> Option<(u64, [u64; 6])> {
        // SVC #0 from AArch64 EL0. ELR names the instruction after SVC.
        if self.frame.syndrome != (0x15 << 26 | 1 << 25)
            || !self
                .frame
                .pc
                .checked_sub(4)
                .is_some_and(|pc| self.in_code(pc))
        {
            return None;
        }
        Some((
            self.frame.registers[8],
            self.frame.registers[..6].try_into().unwrap(),
        ))
    }

    pub(in crate::metal::processor) fn reply(mut self, words: [u64; 3]) -> Option<Self> {
        self.call()?;
        self.frame.registers[..3].copy_from_slice(&words);
        Some(self)
    }

    fn in_code(&self, pc: usize) -> bool {
        pc.is_multiple_of(4)
            && pc >= self.image.executable.0
            && pc
                .checked_add(4)
                .is_some_and(|end| end <= self.image.executable.1)
    }
}

#[unsafe(naked)]
#[rustc_align(2048)]
unsafe extern "C" fn vectors() -> ! {
    naked_asm!(
        ".set user_slot, 0",
        ".rept 16",
        ".if user_slot == 8",
        "b {capture}",
        ".else",
        "mov x0, #user_slot",
        "adrp x16, {terminal}",
        "add x16, x16, :lo12:{terminal}",
        "ldr x16, [x16, #{accept}]",
        "br x16",
        ".endif",
        ".balign 128",
        ".set user_slot, user_slot + 1",
        ".endr",
        capture = sym capture,
        terminal = sym super::super::terminal::LIMEN_ARM_TERMINAL,
        accept = const TerminalSet::ACCEPT,
    );
}

#[unsafe(naked)]
unsafe extern "C" fn enter(_: *mut Frame) {
    naked_asm!(
        // EL1h retains its trusted stack through the entire EL0 step.
        "sub sp, sp, #160",
        "stp x19, x20, [sp, #0]",
        "stp x21, x22, [sp, #16]",
        "stp x23, x24, [sp, #32]",
        "stp x25, x26, [sp, #48]",
        "stp x27, x28, [sp, #64]",
        "stp x29, x30, [sp, #80]",
        "str x18, [sp, #144]",
        "mrs x1, VBAR_EL1",
        "mrs x2, CPACR_EL1",
        "stp x1, x2, [sp, #96]",
        "mrs x1, SP_EL0",
        "stp x1, x0, [sp, #112]",
        "mrs x1, TPIDR_EL0",
        "mrs x3, TPIDRRO_EL0",
        "stp x1, x3, [sp, #128]",
        "ldr x1, [x0, #{thread}]",
        "msr TPIDR_EL0, x1",
        "msr TPIDRRO_EL0, xzr",
        // Keep supervisor FP/SIMD intact and trap all EL0 FP/SIMD.
        "bic x2, x2, #(3 << 20)",
        "orr x2, x2, #(1 << 20)",
        "msr CPACR_EL1, x2",
        "adrp x1, {vectors}",
        "add x1, x1, :lo12:{vectors}",
        "msr VBAR_EL1, x1",
        "ldr x1, [x0, #{stack}]",
        "msr SP_EL0, x1",
        "ldr x1, [x0, #{pc}]",
        "msr ELR_EL1, x1",
        "ldr x1, [x0, #{state}]",
        "and x1, x1, #0xf0000000",
        "orr x1, x1, #0x3c0",
        "msr SPSR_EL1, x1",
        "mov x30, x0",
        "ldp x0, x1, [x30, #0]",
        "ldp x2, x3, [x30, #16]",
        "ldp x4, x5, [x30, #32]",
        "ldp x6, x7, [x30, #48]",
        "ldp x8, x9, [x30, #64]",
        "ldp x10, x11, [x30, #80]",
        "ldp x12, x13, [x30, #96]",
        "ldp x14, x15, [x30, #112]",
        "ldp x16, x17, [x30, #128]",
        "ldp x18, x19, [x30, #144]",
        "ldp x20, x21, [x30, #160]",
        "ldp x22, x23, [x30, #176]",
        "ldp x24, x25, [x30, #192]",
        "ldp x26, x27, [x30, #208]",
        "ldp x28, x29, [x30, #224]",
        "ldr x30, [x30, #240]",
        "isb",
        "eret",
        vectors = sym vectors,
        stack = const offset_of!(Frame, stack),
        pc = const offset_of!(Frame, pc),
        state = const offset_of!(Frame, state),
        thread = const offset_of!(Frame, thread),
    );
}

#[unsafe(naked)]
unsafe extern "C" fn capture() -> ! {
    naked_asm!(
        "sub sp, sp, #256",
        "stp x0, x1, [sp, #0]",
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
        "ldr x0, [sp, #376]",
        "mov x1, sp",
        "mov x2, #31",
        "1: ldr x3, [x1], #8",
        "str x3, [x0], #8",
        "subs x2, x2, #1",
        "b.ne 1b",
        "mrs x1, SP_EL0",
        "mrs x2, ELR_EL1",
        "stp x1, x2, [x0]",
        "mrs x1, SPSR_EL1",
        "mrs x2, ESR_EL1",
        "stp x1, x2, [x0, #16]",
        "mrs x1, TPIDR_EL0",
        "str x1, [x0, #32]",
        "add sp, sp, #256",
        "ldp x1, x2, [sp, #96]",
        "msr VBAR_EL1, x1",
        "msr CPACR_EL1, x2",
        "ldr x1, [sp, #112]",
        "msr SP_EL0, x1",
        "ldp x1, x2, [sp, #128]",
        "msr TPIDR_EL0, x1",
        "msr TPIDRRO_EL0, x2",
        "isb",
        "ldp x19, x20, [sp, #0]",
        "ldp x21, x22, [sp, #16]",
        "ldp x23, x24, [sp, #32]",
        "ldp x25, x26, [sp, #48]",
        "ldp x27, x28, [sp, #64]",
        "ldp x29, x30, [sp, #80]",
        "ldr x18, [sp, #144]",
        "add sp, sp, #160",
        "ret",
    );
}
