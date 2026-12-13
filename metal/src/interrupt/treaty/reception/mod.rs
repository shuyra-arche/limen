//! Ownership of independently delivered lines and their original producers.
//!
//! The common receiver and completion contracts live in [`super::Receive`]
//! and [`super::HardwareClaim`]. The `supervisor` line leases, `registers`
//! provider and `ipi` receiver here implement the RV64 supervisor ABI.
//! The Image selects the registers through `limen_supervisor_interrupts!`.
//! The original interrupt controller retains each outstanding claim.
pub mod controller;
pub mod ipi;
pub mod registers;
pub mod supervisor;
pub mod timer;

pub use crate::memory::access::treaty::register::Barrier;
