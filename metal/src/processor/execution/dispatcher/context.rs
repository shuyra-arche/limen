//! The resident dispatcher is always suspended at an ordinary ABI call.
//! A Unit alone may own a retained asynchronous frame.
use crate::processor::execution::{
    backend::{Frame, Saved},
    continuation::{Continuation, Suspension},
    transfer,
};
use core::cell::UnsafeCell;

#[repr(transparent)]
pub(in crate::processor::execution) struct Context(UnsafeCell<Saved>);

impl Context {
    pub(super) const fn new() -> Self {
        Self(UnsafeCell::new(Saved::EMPTY))
    }

    /// The original dispatcher owns both save areas and both live stacks.
    pub(super) unsafe fn enter(&self, unit: &Continuation, argument: *const ()) {
        unsafe { (transfer::current().switch)(self.0.get(), unit.saved.get(), argument) }
    }

    /// The running Unit leaves to its own suspended dispatcher.
    pub(super) unsafe fn leave(&self, unit: &Continuation) {
        unsafe { (transfer::current().switch)(unit.saved.get(), self.0.get(), core::ptr::null()) }
    }

    /// Only an ordinary entry consumes the caller's argument. A retained
    /// return restores the entire interrupted register set instead.
    pub(super) unsafe fn recover(
        &self,
        unit: &Continuation,
        argument: *const (),
        suspended: Option<&Suspension>,
    ) {
        match suspended {
            Some(original) => unsafe { self.resume(original) },
            None => unsafe { self.enter(unit, argument) },
        }
    }

    /// The original processor owns the admitted, inactive native frame.
    pub(super) unsafe fn resume(&self, original: &Suspension) {
        unsafe { (transfer::current().resume)(original.frame(), self.0.get()) }
    }

    /// Only after the original capture has been retained or legally discarded.
    /// The suspended ABI area cannot be written during this projection.
    pub(in crate::processor::execution) unsafe fn project(&self, frame: &mut Frame) {
        unsafe { (transfer::current().project)(frame, &*self.0.get()) }
    }
}
