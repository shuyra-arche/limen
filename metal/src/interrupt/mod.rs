//! Machine interrupt mechanisms.

pub mod gic;
pub mod riscv;
pub mod timer;
pub mod xapic;

pub mod aarch64;
pub mod riscv64;
pub mod treaty;
pub mod x86_64;
