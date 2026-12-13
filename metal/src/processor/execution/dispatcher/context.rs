//! The resident dispatcher is always suspended at an ordinary ABI call.
//! A Unit alone may own a retained asynchronous frame.
use crate::processor::{
    execution::{backend::continuation::Saved, continuation::Continuation},
    treaty::execution::{NativeFrame, NativeSwitch},
};
use core::cell::UnsafeCell;

#[repr(transparent)]
pub(in crate::processor::execution) struct Context(UnsafeCell<Saved>);

impl Context {
    pub(super) const fn new() -> Self {
        Self(UnsafeCell::new(<Saved as NativeSwitch>::EMPTY))
    }

    /// The original dispatcher owns both save areas and both live stacks.
    pub(super) unsafe fn enter(&self, unit: &Continuation, argument: *const ()) {
        unsafe { Saved::switch(self.0.get(), unit.saved.get(), argument) }
    }

    /// The running Unit leaves to its own suspended dispatcher.
    pub(super) unsafe fn leave(&self, unit: &Continuation) {
        unsafe { Saved::switch(unit.saved.get(), self.0.get(), core::ptr::null()) }
    }

    /// The original processor owns the admitted, inactive native frame.
    pub(in crate::processor::execution) unsafe fn resume<F: NativeFrame<Saved = Saved>>(
        &self,
        frame: &F,
    ) {
        unsafe { frame.resume(self.0.get()) }
    }

    /// Only after the original capture has been retained or legally discarded.
    /// The suspended ABI area cannot be written during this projection.
    pub(in crate::processor::execution) unsafe fn project<F: NativeFrame<Saved = Saved>>(
        &self,
        frame: &mut F,
    ) {
        unsafe { frame.return_to(&*self.0.get()) }
    }
}
