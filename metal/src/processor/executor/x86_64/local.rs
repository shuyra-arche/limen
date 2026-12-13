//! Native local address and stack controls.

use core::cell::OnceCell;

use crate::processor::executor::local::Executor;

use super::minor::Launch;

/// Original resident storage addressed by the native local register.
#[repr(C)]
pub(in crate::processor::executor) struct Storage {
    pub(in crate::processor::executor) executor: Executor,
    launch: OnceCell<Launch>,
}

// Only the entering processor initializes this record, before publishing GS.
// Later access is through its verified ordinary local storage. Other CPUs
// may retain the static material address but never read or write Launch.
unsafe impl Sync for Storage {}

impl Storage {
    pub(in crate::processor::executor) const fn new() -> Self {
        Self {
            executor: Executor::new(),
            launch: OnceCell::new(),
        }
    }

    pub(in crate::processor::executor) fn prepare(&self) {
        // Record the original GDT before publishing the trusted GS address.
        assert!(self.launch.set(Launch::observe()).is_ok());
    }

    pub(super) fn launch(&self) -> Option<Launch> {
        self.launch.get().copied()
    }
}
