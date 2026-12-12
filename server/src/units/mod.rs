//! Kernel-provided operations and their shared request rules.

pub mod communication;
#[cfg(limen_target)]
pub(crate) mod contract;
#[cfg(limen_target)]
pub mod execution;
#[cfg(limen_target)]
pub mod request;
