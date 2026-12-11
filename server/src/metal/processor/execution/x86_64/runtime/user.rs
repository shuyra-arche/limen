//! Server authority for bounded User entry and capture.

use metal::processor::execution::x86_64::{USER_ANCHOR_BYTES, USER_CALL, UserFrame, UserSelectors};

use crate::metal::{
    memory::mmu::treaty::Context,
    processor::{execution::runtime::RuntimeTrap, treaty::user::Image},
};

use super::super::execution;

pub(in crate::metal::processor) struct User {
    context: Context,
    image: Image,
    frame: UserFrame,
}

fn runtime(context: Context) -> Option<&'static RuntimeTrap> {
    let runtime = RuntimeTrap::current()?;
    if !context.is_current() || !runtime.stop_ready() || runtime.material.user_stack.is_none() {
        return None;
    }
    if !unsafe { (execution().integer_user)() } {
        return None;
    }
    Some(runtime)
}

pub(in crate::metal::processor) fn supports(context: Context) -> bool {
    runtime(context).is_some()
}

impl User {
    pub(in crate::metal::processor) fn new(image: Image, context: Context) -> Option<Self> {
        runtime(context)?;
        let mut registers = [0; 15];
        registers[1..3].copy_from_slice(&[image.arguments as u64, image.argument_count as u64]);
        Some(Self {
            context,
            image,
            frame: UserFrame {
                registers,
                stack: image.stack,
                pc: image.entry,
                flags: 2,
                vector: 0,
            },
        })
    }

    pub(in crate::metal::processor) unsafe fn step(mut self) -> Option<Self> {
        let runtime = runtime(self.context)?;
        if !self.in_code(self.frame.pc) {
            return None;
        }
        let layout = runtime.material.layout()?;
        let (code, data) = layout.user_selectors();
        let anchor = runtime.material.user_stack?.top() - USER_ANCHOR_BYTES;
        let selectors = UserSelectors {
            kernel_code: layout.code,
            code,
            data,
        };
        unsafe { (execution().step_user)(&mut self.frame, anchor, selectors) };
        Some(self)
    }

    pub(in crate::metal::processor) fn pc(&self) -> u64 {
        self.frame.pc as u64
    }

    pub(in crate::metal::processor) fn call(&self) -> Option<(u64, [u64; 6])> {
        if self.frame.vector != USER_CALL
            || !self
                .frame
                .pc
                .checked_sub(2)
                .is_some_and(|pc| self.in_code(pc))
        {
            return None;
        }
        Some((
            self.frame.registers[0],
            self.frame.registers[1..7].try_into().unwrap(),
        ))
    }

    pub(in crate::metal::processor) fn reply(mut self, words: [u64; 3]) -> Option<Self> {
        self.call()?;
        [
            self.frame.registers[0],
            self.frame.registers[3],
            self.frame.registers[5],
        ] = words;
        Some(self)
    }

    fn in_code(&self, pc: usize) -> bool {
        self.image.executable.0 <= pc && pc < self.image.executable.1
    }
}
