//! Native local address and stack controls.

use crate::processor::local::ExtensionWindow;
use core::mem::offset_of;

use crate::{
    interrupt::treaty::reception::supervisor::Delivery,
    processor::{
        executor::local::{Executor, ordinary_storage},
        treaty::ProcessorId,
    },
};

/// Original resident storage addressed by the native local register.
#[repr(C)]
pub(in crate::processor::executor) struct Storage {
    native: ExtensionWindow,
    pub(in crate::processor::executor) executor: Executor,
    supervisor: Delivery,
}

const _: () = assert!(offset_of!(Storage, native) == 0);

impl Storage {
    pub(in crate::processor::executor) const fn new() -> Self {
        Self {
            native: ExtensionWindow::new(),
            executor: Executor::new(),
            supervisor: Delivery::new(),
        }
    }
}

// Only the verified owning processor may reach the supervisor delivery
// and native extension window. The latter is accessed only by the masked
// assembly boundaries or its non-nesting IRQ prefix. Neither is remote.
unsafe impl Sync for Storage {}

/// Return the original interrupt-owned delivery record of this ordinary CPU.
pub(crate) fn current_delivery() -> Option<(ProcessorId, &'static Delivery)> {
    let resident = ordinary_storage()?;
    Some((resident.executor.identity(), &resident.supervisor))
}

/// Read the installed address while the original ordinary entry still owns TP.
/// Runtime uses it to bind the next vector to the same resident storage.
pub(in crate::processor) fn trap_storage_address() -> usize {
    unsafe { super::super::registers::chosen().address() }
}

/// A verified ordinary hart has no native extension window to preserve.
pub(in crate::processor) fn trap_storage_integer() -> bool {
    ordinary_storage().is_some_and(|resident| unsafe { resident.native.integer() })
}
