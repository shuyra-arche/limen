//! The installed vector and the local runtime must agree on return.
use super::super::Frame;
use crate::processor::{
    execution::{
        runtime::{Interrupt, RuntimeTrap},
        terminal::Terminal,
    },
    executor::local,
};
pub(in crate::processor::execution) type Source = &'static RuntimeTrap;
impl Interrupt<'_> {
    pub fn vector(&self) -> u8 {
        self.source.material.vector
    }

    pub fn is_current(&self) -> bool {
        local::interrupt_local().is_some_and(|(processor, runtime)| {
            processor == self.processor() && core::ptr::eq(runtime, self.source)
        })
    }
}

impl Interrupt<'_> {
    pub(in crate::processor::execution) fn timer_eligible(&self) -> bool {
        self.is_current()
    }
}
pub(in crate::processor::execution::backend) extern "sysv64" fn dispatch(frame: &mut Frame) {
    let Some((processor, runtime)) = local::interrupt_local() else {
        Terminal::early().reject(format_args!("FAIL Limen IRQ on an unadmitted entry\n"));
    };
    if (super::super::execution().transfer.instruction)(frame).is_none() {
        Terminal::early().reject(format_args!("FAIL Limen IRQ cannot return to this frame\n"));
    }
    runtime.deliver(processor, frame, runtime);
}
