//! Joint operations over independently owned state.

#[cfg(limen_target)]
pub mod access;
pub mod cage;
#[cfg(limen_target)]
pub mod copy;
#[cfg(limen_target)]
pub mod delivery;
#[cfg(limen_target)]
pub mod execution;
mod holding;
pub mod maintenance;
#[cfg(limen_target)]
pub mod mapping;
pub mod sign;

pub use holding::HoldingSource;
#[cfg(limen_target)]
pub use mapping::{ReserveIssuer, RootObservation};
