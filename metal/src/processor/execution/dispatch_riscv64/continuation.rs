//! Metal control of the original RV64 continuations.

pub(in crate::processor::execution) use crate::processor::execution::riscv64::{Frame, Saved};
use core::ops::Range;

use crate::processor::treaty::execution::{NativeFrame, NativeSwitch};

use super::execution;

unsafe impl NativeSwitch for Saved {
    const EMPTY: Self = Saved::EMPTY;

    fn initial(stack: usize, entry: extern "C" fn(*const ()) -> !) -> Self {
        Saved::from_entry(stack, entry)
    }

    unsafe fn switch(outgoing: *mut Self, incoming: *const Self, argument: *const ()) {
        unsafe { (execution().switch)(outgoing, incoming, argument) };
    }

    unsafe fn start_stack(
        stack: usize,
        entry: extern "C" fn(*const ()) -> !,
        argument: *const (),
    ) -> ! {
        unsafe { (execution().start_stack)(stack, entry, argument) }
    }
}

unsafe impl NativeFrame for Frame {
    type Saved = Saved;

    fn valid_for(&self, span: &Range<usize>) -> bool {
        (super::execution().valid_frame)(self, span)
    }

    unsafe fn return_to(&mut self, saved: &Saved) {
        unsafe { (super::execution().project_dispatcher)(self, saved) };
    }

    unsafe fn resume(&self, outgoing: *mut Saved) {
        unsafe { (execution().resume)(self, outgoing) };
    }
}
