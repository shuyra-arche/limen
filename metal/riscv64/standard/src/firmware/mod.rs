//! SBI negotiation and the original native transport.
mod sbi;
#[cfg(target_arch = "riscv64")]
mod transport;
#[cfg(target_arch = "riscv64")]
pub use transport::*;
