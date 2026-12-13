//! Static interrupt-provider selection for one linked Image.
//!
//! The Image selects its native supervisor register provider here. The
//! original local line leases and controller claims keep their existing
//! owners under [`super::treaty`]. The macro remains available at the crate root.

#[doc(hidden)]
pub use crate::interrupt::treaty::reception::registers::SupervisorOperations;

/// Select the native supervisor interrupt registers for the linked Image.
#[macro_export]
macro_rules! limen_supervisor_interrupts {
    ($registers:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_SUPERVISOR_INTERRUPTS: $crate::interrupt::assembly::SupervisorOperations =
            $crate::interrupt::assembly::SupervisorOperations::new::<$registers>();
    };
}

pub use crate::limen_supervisor_interrupts;
