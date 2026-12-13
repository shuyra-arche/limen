//! Native local address and stack controls.

use crate::processor::executor::local::Executor;

/// Original resident storage addressed by the native local register.
#[repr(C)]
pub(in crate::processor::executor) struct Storage {
    pub(in crate::processor::executor) executor: Executor,
}

impl Storage {
    pub(in crate::processor::executor) const fn new() -> Self {
        Self {
            executor: Executor::new(),
        }
    }
}
