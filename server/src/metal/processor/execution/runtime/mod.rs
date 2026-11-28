//! Installed same-level runtime entries, with an ISA-owned save shape.

mod capture;
pub(crate) use capture::{Capture, Handler};
pub use capture::{Entry, Interrupt};

#[cfg(target_arch = "aarch64")]
mod aarch64;
#[cfg(target_arch = "riscv64")]
mod riscv64;
#[cfg(target_arch = "x86_64")]
mod x86_64;

#[cfg(target_arch = "aarch64")]
use self::aarch64 as backend;
#[cfg(target_arch = "riscv64")]
use self::riscv64 as backend;
#[cfg(target_arch = "x86_64")]
use self::x86_64 as backend;

pub use backend::RuntimeTrap;
#[cfg(any(target_arch = "riscv64", target_arch = "aarch64"))]
pub(in crate::metal::processor) use backend::request_return;
#[cfg(target_arch = "riscv64")]
pub use riscv64::Sources;
#[cfg(target_arch = "riscv64")]
pub(in crate::metal::processor) use riscv64::Suspension;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InstallError {
    Context,
    Occupied,
}
