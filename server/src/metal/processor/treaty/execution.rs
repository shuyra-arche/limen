//! Machine execution construction, original continuations and departure receipts.

use core::ops::Range;

use crate::metal::{interrupt::treaty::TimerReceipt, processor::executor::local};

pub(crate) use crate::metal::processor::execution::{
    continuation::Continuation,
    dispatcher::{Dispatcher, LocalExecution, cooperative_ready, cooperative_ready_in},
};

pub use crate::metal::processor::execution::dispatcher::{Dispatchers, Preemption, RuntimeEntry};

use super::{Interrupt, ProcessorId};

/// Whether the native provider admits an ordinary integer continuation
/// through separate processor-local installations of one Context.
pub(crate) const fn paired_context_supported() -> bool {
    cfg!(target_arch = "riscv64")
}

/// The native provider can retain the original timer through an owned-root
/// peer switch and accept its interrupt in the admitted target window.
#[cfg(limen_target)]
pub(crate) const fn funded_peer_supported() -> bool {
    cfg!(target_arch = "riscv64")
}

pub(crate) fn stop_ready() -> bool {
    stop_ready_in(None)
}

/// Observe the original local execution and timer-entry shape. The
/// returned observation does not admit an Occupancy or program a timer.
pub(crate) fn stop_ready_in(context: Option<crate::metal::memory::mmu::treaty::Context>) -> bool {
    crate::metal::processor::execution::dispatcher::stop_execution_profile_in(context)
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
