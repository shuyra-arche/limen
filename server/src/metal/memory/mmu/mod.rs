//! Processor and device address translation mechanisms.

use metal::memory::mmu::descriptor;
pub mod external;
pub mod internal;
mod sv;
pub mod table;
pub mod treaty;
