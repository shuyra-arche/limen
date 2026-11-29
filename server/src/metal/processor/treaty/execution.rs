//! Machine execution construction, original continuations and departure receipts.

use crate::metal::{interrupt::treaty::TimerReceipt, processor::executor::local};

pub(crate) use crate::metal::processor::execution::{
    continuation::Continuation,
    dispatcher::{Dispatcher, LeaveReceipt, LocalExecution, cooperative_ready, start_dispatcher},
};

use super::ProcessorId;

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

/// Resident storage for the machine records, supplied by the trusted image.
pub struct Dispatchers<Occupancy, const CAPACITY: usize> {
    records: [Dispatcher<Occupancy>; CAPACITY],
}

impl<Occupancy, const CAPACITY: usize> Dispatchers<Occupancy, CAPACITY> {
    pub const fn new() -> Self {
        Self {
            records: [const { Dispatcher::new() }; CAPACITY],
        }
    }

    pub(crate) fn records(&'static mut self) -> &'static [Dispatcher<Occupancy>] {
        &self.records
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
