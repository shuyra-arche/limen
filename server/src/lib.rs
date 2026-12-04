#![no_std]
// Hardware fetches the RV64 early trap and Arm vector table at aligned addresses.
#![cfg_attr(
    all(limen_target, any(target_arch = "riscv64", target_arch = "aarch64")),
    feature(fn_align)
)]

// Native guests supply the owner-local fixtures in their own crate root.
macro_rules! native_fixture {
    ($module:item) => {};
}

pub mod basis;
pub mod cross;
pub mod entry;
pub mod metal;

#[cfg(test)]
extern crate std;
