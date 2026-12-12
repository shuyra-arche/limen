//! RISC-V physical interrupt controllers.

#[cfg(limen_handoff = "sbi")]
use crate::memory::access::treaty::register::synchronize_device;

pub mod controller;

/// Ordering for an admitted RV64 I/O mapping. It does not independently
/// prove a device's posted writes have reached its own completion point.
#[derive(Clone, Copy)]
pub struct Barrier {
    private: (),
}

impl Barrier {
    #[cfg(limen_handoff = "sbi")]
    pub const fn native() -> Self {
        Self { private: () }
    }

    pub fn synchronize(self) {
        let Self { private: () } = self;
        #[cfg(limen_handoff = "sbi")]
        synchronize_device();
        #[cfg(not(limen_handoff = "sbi"))]
        unreachable!("RV64 I/O ordering requires an admitted RV64 target");
    }
}
