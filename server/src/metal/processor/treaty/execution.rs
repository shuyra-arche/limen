//! Machine execution construction, original continuations and departure receipts.

use core::ops::Range;

use crate::metal::{interrupt::treaty::TimerReceipt, processor::executor::local};

pub(crate) use crate::metal::processor::execution::{
    continuation::Continuation,
    dispatcher::{Dispatcher, LeaveReceipt, LocalExecution, cooperative_ready, start_dispatcher},
};

use super::{Interrupt, ProcessorId};

pub(crate) fn stop_ready() -> bool {
    cooperative_ready()
        && local::ordinary_local()
            .and_then(|executor| executor.runtime())
            .is_some_and(|runtime| runtime.stop_ready())
}

/// Discover the current Executor's bound machine record. The local
/// locator grants no Unit admission or Occupancy.
pub(crate) fn current<Occupancy: 'static>(
    records: &'static [Dispatcher<Occupancy>],
) -> Option<(ProcessorId, LocalExecution<'static, Occupancy>)> {
    let (id, slot) = local::cooperative_slot(records.as_ptr().addr())?;
    Some((id, unsafe { records.get(slot)?.local() }))
}

pub(crate) fn current_in_interrupt<Occupancy: 'static>(
    records: &'static [Dispatcher<Occupancy>],
    receipt: &TimerReceipt<'_>,
) -> Option<LocalExecution<'static, Occupancy>> {
    let slot = local::interrupt_cooperative_slot(records.as_ptr().addr(), receipt.processor())?;
    Some(unsafe { records.get(slot)?.local() })
}

pub(crate) fn interrupt_dispatcher<Occupancy: 'static>(
    records: &'static [Dispatcher<Occupancy>],
    interrupt: &Interrupt<'_>,
) -> Option<LocalExecution<'static, Occupancy>> {
    let slot = local::interrupt_cooperative_slot(records.as_ptr().addr(), interrupt.processor())?;
    Some(unsafe { records.get(slot)?.local() })
}

/// Resident storage for the machine records, supplied by the trusted image.
pub struct Dispatchers<Occupancy, const CAPACITY: usize> {
    records: [Dispatcher<Occupancy>; CAPACITY],
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct DispatchIdentity(usize);

/// The original machine records, bound once from resident storage.
pub struct DispatchSet<Occupancy: 'static> {
    pub(crate) records: &'static [Dispatcher<Occupancy>],
}

impl<Occupancy: 'static> DispatchSet<Occupancy> {
    pub(crate) fn identity(&self) -> DispatchIdentity {
        DispatchIdentity(self.records.as_ptr().addr())
    }
}

impl<Occupancy, const CAPACITY: usize> Dispatchers<Occupancy, CAPACITY> {
    pub const fn new() -> Self {
        Self {
            records: [const { Dispatcher::new() }; CAPACITY],
        }
    }

    pub(crate) fn bind(&'static mut self) -> DispatchSet<Occupancy> {
        DispatchSet {
            records: &self.records,
        }
    }
}

impl<Occupancy, const CAPACITY: usize> Default for Dispatchers<Occupancy, CAPACITY> {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) enum DispatchError {
    Bound,
    Capacity,
}

/// Ordinary ABI continuation operations for the actual linked save shape.
///
/// # Safety
/// The implementation preserves every state component required by the
/// admitted call ABI and execution profile, including the real stack and
/// resume position. Processor-local controls are not owned by this storage.
/// The selected native ABI and its initial entry must agree. EMPTY is
/// unprepared storage, never itself an entry qualification.
pub(in crate::metal::processor) unsafe trait NativeSwitch:
    Sized
{
    const EMPTY: Self;

    fn initial(stack: usize, entry: extern "C" fn(*const ()) -> !) -> Self;

    /// # Safety
    /// The caller owns the live outgoing save area and the admitted incoming
    /// continuation. Both stacks, save areas, code and arguments remain live
    /// across the transfer. The original local switching conditions hold.
    unsafe fn switch(outgoing: *mut Self, incoming: *const Self, argument: *const ());

    /// # Safety
    /// The original caller has settled every abandoned obligation and owns
    /// the new, aligned, resident stack and entry under the admitted ABI.
    unsafe fn start_stack(
        stack: usize,
        entry: extern "C" fn(*const ()) -> !,
        argument: *const (),
    ) -> !;
}

/// Complete asynchronous frame in the admitted native profile. Its ordinary
/// counterpart must be the exact save shape that this frame can restore.
///
/// # Safety
/// The implementation interprets the actual capture and return ABI. It
/// preserves all state that can be live at the interrupted instruction;
/// the ordinary call-preserved subset alone does not qualify a frame.
pub(in crate::metal::processor) unsafe trait NativeFrame:
    Copy
{
    type Saved: NativeSwitch;

    /// Check the saved instruction and native frame shape, not the caller's
    /// authority to stop or resume an occupancy.
    fn valid_for(&self, span: &Range<usize>) -> bool;

    /// Project the already suspended dispatcher's ordinary ABI continuation.
    /// The original capture must first be retained or legally abandoned.
    /// This only edits the frame; it does not prove actual departure.
    ///
    /// # Safety
    /// The caller owns the admitted native return and exact saved dispatcher.
    unsafe fn return_to(&mut self, saved: &Self::Saved);

    /// Save the new dispatcher and restore the complete original frame.
    ///
    /// # Safety
    /// The caller owns the inactive frame on its original processor under
    /// a valid return relation and covered entry. Its stack and all native
    /// dependencies remain live; the outgoing save area is exclusive.
    unsafe fn resume(&self, outgoing: *mut Self::Saved);
}
