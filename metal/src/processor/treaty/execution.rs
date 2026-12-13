//! Machine execution construction, original continuations and departure receipts.

use crate::{interrupt::treaty::TimerReceipt, processor::executor::local};

pub use crate::processor::execution::{
    continuation::Continuation,
    dispatcher::{Dispatcher, LocalExecution, cooperative_ready, cooperative_ready_in},
};

pub use crate::processor::execution::dispatcher::{Dispatchers, Preemption};

use super::{Interrupt, ProcessorId};

/// Whether the native provider admits an ordinary integer continuation
/// through separate processor-local installations of one Context.
pub fn paired_context_supported() -> bool {
    crate::processor::execution::transfer::current().paired_context
}

/// The native provider can retain the original timer through an owned-root
/// peer switch and accept its interrupt in the admitted target window.
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub fn funded_peer_supported() -> bool {
    crate::processor::execution::transfer::current().funded_peer
}

pub fn stop_ready() -> bool {
    stop_ready_in(None)
}

/// Observe the original local execution and timer-entry shape. The
/// returned observation does not admit an Occupancy or program a timer.
pub fn stop_ready_in(context: Option<crate::memory::mmu::treaty::Context>) -> bool {
    crate::processor::execution::dispatcher::stop_execution_profile_in(context)
        && local::ordinary_local()
            .and_then(|executor| executor.runtime())
            .is_some_and(|runtime| runtime.stop_ready())
}

/// Discover the current Executor's bound machine record. The local
/// locator grants no Unit admission or Occupancy.
pub fn current<Occupancy: 'static>(
    records: &'static [Dispatcher<Occupancy>],
) -> Option<(ProcessorId, LocalExecution<'static, Occupancy>)> {
    let (id, slot) = local::dispatcher_slot(records.as_ptr().addr())?;
    Some((id, unsafe { records.get(slot)?.local() }))
}

pub(crate) fn current_in_interrupt<Occupancy: 'static>(
    records: &'static [Dispatcher<Occupancy>],
    receipt: &TimerReceipt<'_>,
) -> Option<LocalExecution<'static, Occupancy>> {
    let slot = local::interrupt_dispatcher_slot(records.as_ptr().addr(), receipt.processor())?;
    Some(unsafe { records.get(slot)?.local() })
}

pub(crate) fn interrupt_dispatcher<Occupancy: 'static>(
    records: &'static [Dispatcher<Occupancy>],
    interrupt: &Interrupt<'_>,
) -> Option<LocalExecution<'static, Occupancy>> {
    let slot = local::interrupt_dispatcher_slot(records.as_ptr().addr(), interrupt.processor())?;
    Some(unsafe { records.get(slot)?.local() })
}
