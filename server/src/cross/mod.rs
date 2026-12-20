//! Joint execution, holding and message operations.
//!
//! A continuation owns the handoff between a stopped Unit and its wait.
//! The Pager resolves the address. Each native owner completes its own
//! effects. Neither operation delegates its commit or return to this module.

pub mod admission;
pub mod continuation;
pub mod founding;
pub mod holding;
pub mod inspection;
pub mod message;
pub mod occupancy;
pub mod park;
pub mod participation;
