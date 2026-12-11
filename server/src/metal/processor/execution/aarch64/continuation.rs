//! Server control of the original linked native continuations.

use core::ops::Range;

pub(in crate::metal::processor::execution) use metal::processor::execution::arm::{Frame, Saved};

use crate::metal::processor::{
    description::aarch64::status::SavedStatus,
    treaty::execution::{NativeFrame, NativeSwitch},
};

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
        SavedStatus::from_bits(self.state).el1h()
            && self.stack.is_multiple_of(16)
            && self.pc.is_multiple_of(4)
            && span.contains(&self.pc)
    }

    unsafe fn return_to(&mut self, saved: &Saved) {
        unsafe { self.project_dispatcher(saved) };
    }

    unsafe fn resume(&self, outgoing: *mut Saved) {
        unsafe { (super::execution().resume)(self, outgoing) };
    }
}
