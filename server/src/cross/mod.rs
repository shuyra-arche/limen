//! Joint operations over independently owned state.

pub mod cage;
pub mod delivery;
#[cfg(limen_cooperative)]
pub mod direct_dma;
#[cfg(limen_cooperative)]
pub mod execution;
mod holding;
pub mod maintenance;

pub use holding::HoldingSource;
mod mapping;
