//! Metal control of the original linked native continuations.

use core::ops::Range;

pub(in crate::processor::execution) use crate::processor::execution::arm::{Frame, Saved};

use crate::processor::treaty::execution::{NativeFrame, NativeSwitch};

unsafe impl NativeSwitch for Saved {
    const EMPTY: Self = Saved::EMPTY;

    fn initial(stack: usize, entry: extern "C" fn(*const ()) -> !) -> Self {
        (super::execution().initial)(stack, entry)
    }

    unsafe fn switch(outgoing: *mut Self, incoming: *const Self, argument: *const ()) {
        unsafe { (super::execution().switch)(outgoing, incoming, argument) };
    }

    unsafe fn start_stack(
        stack: usize,
        entry: extern "C" fn(*const ()) -> !,
        argument: *const (),
    ) -> ! {
        unsafe { (super::execution().start_stack)(stack, entry, argument) }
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
        unsafe { (super::execution().resume)(self, outgoing) };
    }
}
