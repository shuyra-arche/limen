//! Machine execution representations and their native operations.

pub(crate) mod transfer;
pub use transfer::{NativeFrame, NativeSwitch};
pub mod arm;
pub mod riscv64;
pub mod x86_64;

pub(super) mod accounting;
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub(super) mod continuation;
#[cfg_attr(
    not(any(limen_image = "elf", limen_image = "pecoff")),
    expect(
        dead_code,
        reason = "only a native dispatcher produces Leave receipts for settlement"
    )
)]
pub(super) mod departure;
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub(super) mod dispatcher;
pub(super) mod extension;
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub(super) mod runtime;
pub(crate) mod terminal;
#[cfg(not(any(limen_image = "elf", limen_image = "pecoff")))]
pub(super) mod unavailable;

#[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
pub(crate) mod dispatch_aarch64;
#[cfg(limen_handoff = "sbi")]
pub(crate) mod dispatch_riscv64;
#[cfg(all(limen_handoff = "uefi", target_arch = "x86_64"))]
pub(crate) mod dispatch_x86_64;

// Native execution is selected once.
#[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
pub(super) use self::dispatch_aarch64 as backend;
#[cfg(limen_handoff = "sbi")]
pub(super) use self::dispatch_riscv64 as backend;
#[cfg(all(limen_handoff = "uefi", target_arch = "x86_64"))]
pub(super) use self::dispatch_x86_64 as backend;
