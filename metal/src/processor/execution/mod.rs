//! Machine execution representations and their native operations.

pub(in crate::processor) mod transfer;
pub use transfer::{NativeFrame, NativeSwitch};
mod user;
pub use user::NativeUser;
pub mod arm;
pub mod riscv64;
pub mod x86_64;

#[path = "dispatcher/accounting.rs"]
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
#[path = "dispatcher/departure.rs"]
pub(super) mod departure;
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub(super) mod dispatcher;
pub(super) mod extension;
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub(super) mod runtime;
pub(crate) mod terminal;
#[cfg(not(any(limen_image = "elf", limen_image = "pecoff")))]
pub(super) mod unavailable;

// Only the callback ABI is fixed here. Each Image binds its provider
// through the typed operations accepted by that ABI.
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
#[cfg_attr(target_arch = "aarch64", path = "arm/adapter/mod.rs")]
#[cfg_attr(target_arch = "riscv64", path = "riscv64/adapter/mod.rs")]
#[cfg_attr(target_arch = "x86_64", path = "x86_64/adapter/mod.rs")]
pub(crate) mod backend;
