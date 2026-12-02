#![no_std]
// Hardware fetches the RV64 early trap and Arm vector table at aligned addresses.
#![cfg_attr(
    all(limen_target, any(target_arch = "riscv64", target_arch = "aarch64")),
    feature(fn_align)
)]

pub mod basis;
#[cfg(limen_cooperative)]
pub mod cross;
pub mod entry;
pub mod metal;

#[cfg(all(feature = "verification", limen_cooperative))]
#[path = "../tests/basis/nest/delivery.rs"]
pub mod verification;

#[cfg(test)]
extern crate std;
