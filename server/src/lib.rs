#![no_std]
// The RV64 early trap and runtime entry are fetched at aligned addresses.
#![cfg_attr(all(limen_target, target_arch = "riscv64"), feature(fn_align))]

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
