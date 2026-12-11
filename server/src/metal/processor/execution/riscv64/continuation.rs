//! Server control of the original RV64 continuations.

use core::ops::Range;
pub(in crate::metal::processor::execution) use metal::processor::execution::riscv64::{
    Frame, Saved,
};

use crate::metal::processor::{
    description::riscv64::status::Status,
    treaty::execution::{NativeFrame, NativeSwitch},
};

use super::{execution, profile};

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
        let status = Status::from_bits(self.status);
        span.contains(&self.pc) && status.previous_supervisor() && profile::integer(status)
    }

    unsafe fn return_to(&mut self, saved: &Saved) {
        unsafe { self.project_dispatcher(saved) };
    }

    unsafe fn resume(&self, outgoing: *mut Saved) {
        unsafe { (execution().resume)(self, outgoing) };
    }
}
