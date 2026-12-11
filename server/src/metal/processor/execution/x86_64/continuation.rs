//! Server admission and authority for the original x86_64 continuations.

use core::ops::Range;
pub(in crate::metal::processor::execution) use metal::processor::execution::x86_64::{
    Frame, Saved,
};

use crate::metal::processor::{
    description::x86_64::status,
    treaty::execution::{NativeFrame, NativeSwitch},
};

use super::execution;

unsafe impl NativeSwitch for Saved {
    const EMPTY: Self = Saved::EMPTY;

    fn initial(stack: usize, entry: extern "C" fn(*const ()) -> !) -> Self {
        (execution().initial)(stack, entry)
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
        let flags = status::Flags::from_bits(self.flags);
        status::CodeSelector::from_bits(self.cs as u16).ring_zero()
            && !flags.nested_task()
            && !flags.virtual_8086()
            && !flags.trap_enabled()
            && self.rsp != 0
            && span.contains(&self.rip)
    }

    unsafe fn return_to(&mut self, saved: &Self::Saved) {
        unsafe { self.project_dispatcher(saved) };
    }

    unsafe fn resume(&self, outgoing: *mut Self::Saved) {
        unsafe { (execution().resume)(self, outgoing) };
    }
}
