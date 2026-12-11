//! One original PE's architected GIC CPU Interface.

#[cfg(all(limen_target, target_arch = "aarch64"))]
mod native;
#[cfg(all(limen_target, target_arch = "aarch64"))]
#[doc(hidden)]
pub use metal::interrupt::gic::Group1Operations;
#[cfg(all(limen_target, target_arch = "aarch64"))]
pub(super) use native::local;
#[cfg(all(limen_target, target_arch = "aarch64"))]
pub use native::{Claim, CpuInterface, Wake, available};

/// Select the GIC Group 1 CPU registers of the linked Image's Platform.
#[cfg(all(limen_target, target_arch = "aarch64"))]
#[macro_export]
macro_rules! limen_gic_cpu_registers {
    ($registers:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_GIC_GROUP1:
            $crate::metal::interrupt::aarch64::gic::cpu_interface::Group1Operations =
            $crate::metal::interrupt::aarch64::gic::cpu_interface::Group1Operations::new::<
                $registers,
            >();
    };
}
