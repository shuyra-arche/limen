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

#[path = "../../src/basis/mod.rs"]
pub mod basis;
#[path = "../../src/cross/mod.rs"]
pub mod cross;
#[path = "../../src/entry/mod.rs"]
pub mod entry;
#[path = "../../src/metal/mod.rs"]
pub mod metal;

#[cfg(limen_target)]
#[path = "../../tests/basis/nest/mod.rs"]
pub mod verification;

// Evidence only; expose the real local Sign index without changing its production API.
#[cfg(limen_target)]
#[path = "../../benches/basis/sign/deadline.rs"]
pub mod sign_cost;
