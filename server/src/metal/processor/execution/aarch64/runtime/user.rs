//! Bounded EL0 integer steps with a synchronous supervisor return.

use metal::processor::execution::arm::UserFrame;

use crate::metal::{
    memory::mmu::treaty::Context,
    processor::{execution::runtime::RuntimeTrap, treaty::user::Image},
};

pub(in crate::metal::processor) struct User {
    context: Context,
    image: Image,
    frame: UserFrame,
}

pub(in crate::metal::processor) fn supports(context: Context) -> bool {
    let integer = unsafe { (super::super::execution().integer_user)() };
    context.is_current() && integer && RuntimeTrap::current().is_some_and(RuntimeTrap::stop_ready)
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
            frame: UserFrame {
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
        unsafe { (super::super::execution().enter_user)(&mut self.frame) };
        Some(self)
    }

    pub(in crate::metal::processor) fn pc(&self) -> u64 {
        self.frame.pc as u64
    }

    pub(in crate::metal::processor) fn call(&self) -> Option<(u64, [u64; 6])> {
        // SVC #0 from AArch64 EL0. ELR names the instruction after SVC.
        if !self.frame.is_svc_zero()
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
