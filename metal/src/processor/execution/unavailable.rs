//! Portable builds have no native save area or resident dispatcher record.

use core::{convert::Infallible, marker::PhantomData, ops::Range};

use super::{
    accounting::Accounting,
    departure::{DispatchSet, LeaveReceipt, TimerRecovery},
};
use crate::{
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

/// Empty storage has no saved state. Preparation requires a native provider.
pub struct Continuation(());

impl Continuation {
    pub const fn new() -> Self {
        Self(())
    }
    pub unsafe fn try_prepare(&self, _: usize, _: extern "C" fn(*const ()) -> !) -> bool {
        false
    }

    pub unsafe fn retire(&self) {
        unreachable!("no prepared native continuation")
    }

    pub unsafe fn suspended(&self) -> bool {
        unreachable!("no prepared native continuation")
    }
}

pub struct Dispatcher<Occupancy>(Infallible, PhantomData<Occupancy>);

// The native dispatcher accepts Send occupancies. Portable records cannot exist.
unsafe impl<Occupancy: Send> Sync for Dispatcher<Occupancy> {}

pub struct LocalExecution<'a, Occupancy> {
    record: &'a Dispatcher<Occupancy>,
    local: PhantomData<*mut ()>,
}

pub fn current<Occupancy>(
    _: &'static [Dispatcher<Occupancy>],
) -> Option<(ProcessorId, LocalExecution<'static, Occupancy>)> {
    None
}

pub fn cooperative_ready_in(_: Option<Context>) -> bool {
    false
}

pub fn stop_ready() -> bool {
    stop_ready_in(None)
}

pub fn stop_ready_in(_: Option<Context>) -> bool {
    false
}

pub fn cooperative_ready() -> bool {
    false
}

impl<Occupancy: Copy + Eq + 'static> DispatchSet<Occupancy> {
    pub fn resident_dispatcher(
        &self,
    ) -> Result<(ProcessorId, LocalExecution<'static, Occupancy>), DispatchError> {
        Err(DispatchError::Unsupported)
    }
}

impl<Occupancy: Copy + Eq> LocalExecution<'_, Occupancy> {
    pub fn on_dispatcher_stack(&self) -> bool {
        match self.record.0 {}
    }

    pub fn on_stack(&self, _: Range<usize>) -> bool {
        match self.record.0 {}
    }

    pub fn running(&self) -> Option<Occupancy> {
        match self.record.0 {}
    }

    pub fn running_context(&self) -> Option<(Occupancy, Option<Context>)> {
        match self.record.0 {}
    }

    pub fn prepared(&self) -> Option<Occupancy> {
        match self.record.0 {}
    }

    pub fn can_prepare(&self) -> bool {
        match self.record.0 {}
    }

    pub fn prepare(&self, _: Occupancy) {
        match self.record.0 {}
    }

    pub fn withdraw_prepared(&self, _: Occupancy) {
        match self.record.0 {}
    }

    pub fn arm_prepared(&self, _: Occupancy, _: Context) {
        match self.record.0 {}
    }

    pub unsafe fn enter_armed(&self, _: Occupancy, _: &Continuation, _: *const ()) {
        match self.record.0 {}
    }

    pub fn deny_metered_entry(&self, _: Occupancy) -> bool {
        match self.record.0 {}
    }

    pub(crate) unsafe fn cancel_unstarted(&self, _: Occupancy, _: Option<Context>) {
        match self.record.0 {}
    }

    pub unsafe fn permits_recovery(&self, _: &Continuation, _: &Range<usize>) -> bool {
        match self.record.0 {}
    }

    pub unsafe fn permits_recovery_in(
        &self,
        _: &Continuation,
        _: &Range<usize>,
        _: Option<Context>,
    ) -> bool {
        false
    }

    pub unsafe fn enter(&self, _: Occupancy, _: Option<Context>, _: &Continuation, _: *const ()) {
        match self.record.0 {}
    }

    pub unsafe fn enter_recoverable(
        &self,
        _: Occupancy,
        _: Option<Context>,
        _: TimerRecovery,
        _: *const (),
        _: Range<usize>,
    ) {
        match self.record.0 {}
    }

    pub unsafe fn enter_discardable(
        &self,
        _: Occupancy,
        _: &Continuation,
        _: *const (),
        _: Range<usize>,
    ) {
        match self.record.0 {}
    }

    pub unsafe fn leave(&self, _: Occupancy, _: &Continuation) {
        match self.record.0 {}
    }

    pub fn accounting(&self) -> &Accounting<Occupancy> {
        match self.record.0 {}
    }

    pub fn stopped(&self) -> Option<LeaveReceipt<Occupancy>> {
        match self.record.0 {}
    }

    pub fn settle(&self, _: LeaveReceipt<Occupancy>) {
        match self.record.0 {}
    }

    pub unsafe fn permits_fault_resume(
        &self,
        _: &Continuation,
        _: PageFaultReport,
        _: Context,
    ) -> bool {
        match self.record.0 {}
    }

    pub unsafe fn resume_page_fault(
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
    pub fn allow_page_fault_in(&self, _: Range<usize>, _: &'static Continuation) -> bool {
        match self.record.0 {}
    }

    pub fn allow_stop_in(&self, _: Range<usize>) -> bool {
        match self.record.0 {}
    }
}

pub const fn paired_context_supported() -> bool {
    false
}
pub const fn funded_peer_supported() -> bool {
    false
}

pub enum InitialEntry {}
impl InitialEntry {
    pub fn is_current(&self) -> bool {
        match *self {}
    }
}

pub struct Dispatchers<O, const N: usize>(Infallible, PhantomData<O>);
impl<O: Copy + Eq + 'static, const N: usize> Dispatchers<O, N> {
    pub fn complete(&self) -> bool {
        match self.0 {}
    }
    pub fn bind(&'static mut self) -> DispatchSet<O> {
        match self.0 {}
    }
}
impl<O: Copy + Eq + 'static> DispatchSet<O> {
    pub fn on_mapped_minor(&self) -> bool {
        false
    }
}
impl<O: Copy + Eq> LocalExecution<'_, O> {
    pub unsafe fn leave_funded_user_stop(&self, _: O, _: &Continuation) {
        match self.record.0 {}
    }
}

impl<O: Copy + Eq> LocalExecution<'_, O> {
    pub fn prepare_peer(&self, _: O) {
        match self.record.0 {}
    }
    pub fn prepared_peer(&self, _: O) -> bool {
        match self.record.0 {}
    }
    pub fn arm_peer(&self, _: O, _: Context) {
        match self.record.0 {}
    }
    pub unsafe fn enter_peer(&self, _: O, _: &Continuation, _: *const ()) {
        match self.record.0 {}
    }
    pub unsafe fn enter_funded_peer(
        &self,
        _: O,
        _: Context,
        _: &'static Continuation,
        _: *const (),
        _: Option<Range<usize>>,
    ) {
        match self.record.0 {}
    }
    pub fn release_peer(&self, _: O) -> bool {
        match self.record.0 {}
    }
}

pub enum LaunchRecord {}
pub unsafe fn arm_secondary(_: Range<usize>) -> bool {
    false
}
impl<O, const N: usize> Dispatchers<O, N> {
    pub fn prepare_runtime(&mut self, _: ProcessorId) -> bool {
        match self.0 {}
    }
    pub fn supply_minor(&mut self, _: usize, _: &'static LaunchRecord) -> bool {
        match self.0 {}
    }
}
impl<O: 'static> DispatchSet<O> {
    pub unsafe fn run<T>(
        &self,
        _: &'static super::departure::RuntimeEntry<T>,
    ) -> Result<!, DispatchError> {
        Err(DispatchError::Unsupported)
    }
    pub unsafe fn run_in_context<T>(
        &self,
        _: Context,
        _: &'static super::departure::RuntimeEntry<T>,
    ) -> Result<!, DispatchError> {
        Err(DispatchError::Unsupported)
    }
    pub fn resident_stack_range(&self) -> Result<Range<usize>, DispatchError> {
        Err(DispatchError::Unsupported)
    }
}
