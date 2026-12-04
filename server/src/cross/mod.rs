//! Joint operations over independently owned state.

pub mod access;
pub mod cage;
pub mod copy;
pub mod delivery;
pub mod execution;
mod holding;
pub mod maintenance;
pub mod mapping;
pub mod sign;

pub use holding::HoldingSource;
pub use mapping::{ReserveIssuer, RootObservation};
