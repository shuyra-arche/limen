//! Static provider selection for one linked Image.
//!
//! These macros bind the Image's original register, startup, terminal and
//! execution providers. Runtime consumers use [`super::treaty`]; providers
//! implement the contracts in [`super::local`], [`super::entry`] and
//! [`super::execution`]. No binding creates runtime ownership or storage.
//!
//! The macros remain available at the crate root. Their hidden expansion
//! support lives here so it does not become part of the consumer treaty.

#[doc(hidden)]
pub use super::execution::backend::binding::*;
#[doc(hidden)]
pub use super::local::RegisterSet;

/// Define the immutable processor register operations of one linked Image.
#[macro_export]
macro_rules! limen_processor_registers {
    ($registers:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_PROCESSOR_REGISTERS: $crate::processor::assembly::RegisterSet =
            $crate::processor::assembly::RegisterSet::new::<$registers>();
    };
}

pub use crate::limen_processor_registers;
#[cfg(target_arch = "riscv64")]
pub use crate::{limen_riscv_execution, limen_riscv_startup, limen_riscv_terminal};
#[cfg(target_arch = "aarch64")]
pub use crate::{limen_arm_execution, limen_arm_startup, limen_arm_terminal};
#[cfg(target_arch = "x86_64")]
pub use crate::{limen_x86_execution, limen_x86_startup, limen_x86_terminal};
