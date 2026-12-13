//! Ownership of independently delivered lines and their original producers.
pub mod controller;
pub mod ipi;
pub mod registers;
pub mod supervisor;
pub mod timer;

pub use crate::memory::access::treaty::register::Barrier;
