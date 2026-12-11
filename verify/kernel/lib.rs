//! Kernel sources linked by the native verification images.
#![no_std]
#![cfg_attr(
    all(limen_target, any(target_arch = "riscv64", target_arch = "aarch64")),
    feature(fn_align)
)]

macro_rules! native_fixture {
    ($module:item) => {
        #[cfg(limen_target)]
        $module
    };
}

#[path = "../../server/src/basis/mod.rs"]
pub mod basis;
#[path = "../../server/src/cross/mod.rs"]
pub mod cross;
#[path = "../../server/src/entry/mod.rs"]
pub mod entry;
#[path = "../../server/src/metal/mod.rs"]
pub mod metal;

#[cfg(limen_target)]
#[path = "../../server/tests/basis/nest/mod.rs"]
pub mod verification;
