//! Machine execution representations and their native operations.

pub mod arm;
pub mod riscv64;
pub mod x86_64;

pub(super) mod accounting;
#[cfg(limen_target)]
pub(super) mod continuation;
#[cfg_attr(
    not(limen_target),
    expect(
        dead_code,
        reason = "only a native dispatcher produces Leave receipts for settlement"
    )
)]
pub(super) mod departure;
#[cfg(limen_target)]
pub(super) mod dispatcher;
pub(super) mod extension;
#[cfg(limen_target)]
pub(super) mod runtime;
pub(crate) mod terminal;
#[cfg(not(limen_target))]
pub(super) mod unavailable;

#[cfg(any(test, all(limen_target, target_arch = "aarch64")))]
pub(crate) mod dispatch_aarch64;
#[cfg(any(test, all(limen_target, target_arch = "riscv64")))]
pub(crate) mod dispatch_riscv64;
#[cfg(any(test, all(limen_target, target_arch = "x86_64")))]
pub(crate) mod dispatch_x86_64;

// Native execution is selected once. Host tests compile only pure profiles.
#[cfg(all(limen_target, target_arch = "aarch64"))]
pub(super) use self::dispatch_aarch64 as backend;
#[cfg(all(limen_target, target_arch = "riscv64"))]
pub(super) use self::dispatch_riscv64 as backend;
#[cfg(all(limen_target, target_arch = "x86_64"))]
pub(super) use self::dispatch_x86_64 as backend;
