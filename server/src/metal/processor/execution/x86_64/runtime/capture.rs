//! Server dispatch of the original IRQ capture.

use core::ops::Range;

use crate::metal::{
    interrupt::treaty::TimerReceipt,
    processor::{
        description::x86_64::status,
        execution::{
            continuation::Continuation,
            runtime::{Capture, Interrupt, Return, RuntimeTrap},
            terminal::Terminal,
        },
        executor::local,
        treaty::execution::NativeFrame,
    },
};

use super::super::continuation::Frame;

/// The live original frame and installed vector relation.
pub(in crate::metal::processor::execution) struct Native<'frame> {
    runtime: &'static RuntimeTrap,
    frame: &'frame mut Frame,
    returning: &'frame mut Option<Return>,
}

impl Interrupt<'_> {
    pub fn vector(&self) -> u8 {
        self._native.runtime.material.vector
    }

    pub(in crate::metal) fn is_current(&self) -> bool {
        local::interrupt_local().is_some_and(|(processor, runtime)| {
            processor == self.processor() && core::ptr::eq(runtime, self._native.runtime)
        })
    }
}

/// Request a single return after the original timer receiver accepted the
/// live vector. Only the common execution owner can supply the continuation.
pub(in crate::metal::processor) fn request_return(
    receipt: &mut TimerReceipt<'_>,
    span: &Range<usize>,
    dispatcher: &'static Continuation,
    retain: Option<&'static Continuation>,
) -> bool {
    let irq = receipt.interrupt_mut();
    if !irq.is_current() || !irq._native.frame.valid_for(span) || irq._native.returning.is_some() {
        return false;
    }
    *irq._native.returning = Some(Return::new(dispatcher, retain));
    true
}

pub(in crate::metal::processor::execution::x86_64) extern "sysv64" fn dispatch(frame: &mut Frame) {
    let Some((processor, runtime)) = local::interrupt_local() else {
        Terminal::early().reject(format_args!("FAIL Limen IRQ on an unadmitted entry\n"));
    };
    let flags = status::Flags::from_bits(frame.flags);
    if !status::CodeSelector::from_bits(frame.cs as u16).ring_zero()
        || flags.nested_task()
        || flags.virtual_8086()
    {
        Terminal::early().reject(format_args!("FAIL Limen IRQ cannot return to this frame\n"));
    }
    let mut returning = None;
    let native = Native {
        runtime,
        frame,
        returning: &mut returning,
    };
    runtime.handle(Capture::Interrupt(Interrupt::new(processor, native)));
    if let Some(returning) = returning {
        unsafe { returning.complete(processor, frame) };
    }
}
