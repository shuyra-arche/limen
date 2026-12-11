//! Processor and device address translation mechanisms.

use metal::memory::mmu::descriptor;
pub mod external;
pub mod internal;
#[cfg(limen_target)]
pub(in crate::metal) mod native_ops;
mod sv;
pub mod table;
pub mod treaty;
