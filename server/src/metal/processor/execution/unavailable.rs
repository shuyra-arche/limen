//! Portable builds have no native save area or resident dispatcher record.

use core::{convert::Infallible, marker::PhantomData, ops::Range};

use super::{
    accounting::Accounting,
    departure::{DispatchSet, LeaveReceipt, TimerRecovery},
};
use crate::metal::{
    memory::mmu::treaty::Context,
    processor::treaty::{DispatchError, PageFaultReport, ProcessorId},
};

/// An interrupt cannot be received without an installed native trap frame.
pub struct Interrupt<'frame>(Infallible, PhantomData<(&'frame mut (), *mut ())>);

impl Interrupt<'_> {
    pub fn processor(&self) -> ProcessorId {
        match self.0 {}
    }
}

pub(crate) enum Continuation {}

impl Continuation {
    pub(crate) unsafe fn prepare(&self, _: usize, _: extern "C" fn(*const ()) -> !) {
        match *self {}
    }

    pub(crate) unsafe fn retire(&self) {
        match *self {}
    }

    pub(crate) unsafe fn suspended(&self) -> bool {
        match *self {}
    }
}

pub(crate) struct Dispatcher<Occupancy>(Infallible, PhantomData<Occupancy>);

// The native dispatcher accepts Send occupancies. Portable records cannot exist.
unsafe impl<Occupancy: Send> Sync for Dispatcher<Occupancy> {}

pub(crate) struct LocalExecution<'a, Occupancy> {
    record: &'a Dispatcher<Occupancy>,
    local: PhantomData<*mut ()>,
}

pub(crate) fn current<Occupancy>(
    _: &'static [Dispatcher<Occupancy>],
) -> Option<(ProcessorId, LocalExecution<'static, Occupancy>)> {
    None
}

pub(crate) fn cooperative_ready_in(_: Option<Context>) -> bool {
    false
}

pub(crate) fn stop_ready() -> bool {
    stop_ready_in(None)
}

pub(crate) fn stop_ready_in(_: Option<Context>) -> bool {
    false
}

pub(crate) fn cooperative_ready() -> bool {
    false
}

impl<Occupancy: Copy + Eq + 'static> DispatchSet<Occupancy> {
    pub(crate) fn resident_dispatcher(
        &self,
    ) -> Result<(ProcessorId, LocalExecution<'static, Occupancy>), DispatchError> {
        Err(DispatchError::Unsupported)
    }
}

impl<Occupancy: Copy + Eq> LocalExecution<'_, Occupancy> {
    pub(crate) fn on_dispatcher_stack(&self) -> bool {
        match self.record.0 {}
    }

    pub(crate) fn on_stack(&self, _: Range<usize>) -> bool {
        match self.record.0 {}
    }

    pub(crate) fn running(&self) -> Option<Occupancy> {
        match self.record.0 {}
    }

    pub(crate) fn running_context(&self) -> Option<(Occupancy, Option<Context>)> {
        match self.record.0 {}
    }

    pub(crate) fn prepared(&self) -> Option<Occupancy> {
        match self.record.0 {}
    }

    pub(crate) fn can_prepare(&self) -> bool {
        match self.record.0 {}
    }

    pub(crate) fn prepare(&self, _: Occupancy) {
        match self.record.0 {}
    }

    pub(crate) fn withdraw_prepared(&self, _: Occupancy) {
        match self.record.0 {}
    }

    pub(crate) fn arm_prepared(&self, _: Occupancy, _: Context) {
        match self.record.0 {}
    }

    pub(crate) unsafe fn enter_armed(&self, _: Occupancy, _: &Continuation, _: *const ()) {
        match self.record.0 {}
    }

    pub(crate) fn deny_metered_entry(&self, _: Occupancy) -> bool {
        match self.record.0 {}
    }

    pub(crate) unsafe fn cancel_unstarted(&self, _: Occupancy, _: Option<Context>) {
        match self.record.0 {}
    }

    pub(crate) unsafe fn permits_recovery(&self, _: &Continuation, _: &Range<usize>) -> bool {
        match self.record.0 {}
    }

    pub(crate) unsafe fn permits_recovery_in(
        &self,
        _: &Continuation,
        _: &Range<usize>,
        _: Option<Context>,
    ) -> bool {
        false
    }

    pub(crate) unsafe fn enter(
        &self,
        _: Occupancy,
        _: Option<Context>,
        _: &Continuation,
        _: *const (),
    ) {
        match self.record.0 {}
    }

    pub(crate) unsafe fn enter_recoverable(
        &self,
        _: Occupancy,
        _: Option<Context>,
        _: TimerRecovery,
        _: *const (),
        _: Range<usize>,
    ) {
        match self.record.0 {}
    }

    pub(crate) unsafe fn enter_discardable(
        &self,
        _: Occupancy,
        _: &Continuation,
        _: *const (),
        _: Range<usize>,
    ) {
        match self.record.0 {}
    }

    pub(crate) unsafe fn leave(&self, _: Occupancy, _: &Continuation) {
        match self.record.0 {}
    }

    pub(crate) fn accounting(&self) -> &Accounting<Occupancy> {
        match self.record.0 {}
    }

    pub(crate) fn stopped(&self) -> Option<LeaveReceipt<Occupancy>> {
        match self.record.0 {}
    }

    pub(crate) fn settle(&self, _: LeaveReceipt<Occupancy>) {
        match self.record.0 {}
    }

    pub(crate) unsafe fn permits_fault_resume(
        &self,
        _: &Continuation,
        _: PageFaultReport,
        _: Context,
    ) -> bool {
        match self.record.0 {}
    }

    pub(crate) unsafe fn resume_page_fault(
        &self,
        _: Occupancy,
        _: &'static Continuation,
        _: PageFaultReport,
        _: Context,
    ) {
        match self.record.0 {}
    }
}

impl<Occupancy: Copy + Eq> LocalExecution<'static, Occupancy> {
    pub(crate) fn allow_page_fault_in(&self, _: Range<usize>, _: &'static Continuation) -> bool {
        match self.record.0 {}
    }

    pub(crate) fn allow_stop_in(&self, _: Range<usize>) -> bool {
        match self.record.0 {}
    }
}
