//! Joint operations over independently owned state.

pub mod access;
pub mod copy;
pub mod delivery;
pub mod execution;
pub mod founding;
pub mod holding;
pub mod inspection;
pub mod maintenance;
pub mod mapping;

pub use holding::HoldingSource;
pub use mapping::{ReserveIssuer, RootObservation};
