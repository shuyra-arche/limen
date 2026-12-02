//! Joint memory operations at the actual owner boundary.
pub(crate) mod context;
pub(crate) mod effect;
pub mod external;
pub mod fixed;
pub mod internal;
pub(crate) mod projection;
mod source;
pub use context::RootObservation;
pub use internal::ReserveIssuer;
