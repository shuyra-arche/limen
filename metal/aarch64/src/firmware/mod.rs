//! PSCI negotiation and the original native transport.
mod psci;
#[cfg(target_arch = "aarch64")]
mod transport;
#[cfg(target_arch = "aarch64")]
pub use transport::*;
