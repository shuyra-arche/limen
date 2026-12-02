//! Joint operations over independently owned state.

#[cfg(limen_cooperative)]
pub mod access;
pub mod cage;
pub mod delivery;
#[cfg(limen_cooperative)]
pub mod execution;
mod holding;
pub mod maintenance;

pub use holding::HoldingSource;
mod mapping;
pub use mapping::{CpuContextSlot, CpuProgress, ReserveIssuer, RootObservation};
