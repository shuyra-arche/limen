//! Dispatch and return decisions for the admitted original IRQ capture.

use crate::processor::execution::arm::Frame;
use crate::processor::execution::dispatcher::Context;
use core::ops::Range;

use crate::{
    interrupt::treaty::TimerReceipt,
    processor::{
        description::aarch64::status::SavedStatus,
        execution::{
            continuation::Continuation,
            runtime::{Capture, Interrupt, Return},
        },
        executor::local,
    },
};

/// The live original EL1 frame.
pub(in crate::processor::execution) struct Native<'frame> {
    frame: &'frame mut Frame,
    returning: &'frame mut Option<Return>,
}

/// Request a single qualified native return, retaining the complete original
/// frame only when the owning execution explicitly permits suspension.
pub(in crate::processor::execution) fn request_return(
    receipt: &mut TimerReceipt<'_>,
    span: &Range<usize>,
    dispatcher: &'static Context,
    retain: Option<&'static Continuation>,
) -> bool {
    let interrupt = receipt.interrupt_mut();
    Return::select(
        interrupt._native.returning,
        interrupt._native.frame,
        span,
        dispatcher,
        retain,
    )
}

pub(in crate::processor::execution) extern "C" fn dispatch(frame: &mut Frame) -> bool {
    if !SavedStatus::from_bits(frame.state).el1h() {
        return false;
    }
    let Some((processor, runtime)) = local::interrupt_local() else {
        return false;
    };
    let mut returning = None;
    let native = Native {
        frame,
        returning: &mut returning,
    };
    runtime.handle(Capture::Interrupt(Interrupt::new(processor, native)));
    if let Some(returning) = returning {
        unsafe { returning.complete(processor, frame) };
    }
    true
}
