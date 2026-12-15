//! Native providers for QEMU virt.

pub use crate::limen_qemu_aarch64_bind as bind;
#[doc(hidden)]
pub use metal::memory::access::assembly::{limen_cache_publication, limen_device_barrier};
#[doc(hidden)]
pub use metal::memory::mmu::assembly::limen_arm_translation;
#[doc(hidden)]
pub use metal::processor::assembly::{
    limen_arm_execution, limen_arm_startup, limen_arm_terminal, limen_processor_registers,
};
pub use metal_aarch64::cache::Cache as CacheMaintenance;
pub use metal_aarch64::chrono::VirtualCounter as CounterRegister;
pub use metal_aarch64::device::Barrier as DeviceBarrier;
pub use metal_aarch64::firmware::ArmSmccc as PsciTransport;
pub use metal_aarch64::interrupt::gic::SystemRegisters as GicCpuRegisters;
pub use metal_aarch64::interrupt::timer::VirtualComparator;
pub use metal_aarch64::limen_gic_cpu_registers;
pub use metal_aarch64::limen_virtual_comparator;
pub use metal_aarch64::mmu::Translation as MmuRegisters;
pub use metal_aarch64::processor::Native as ProcessorMasking;
pub use metal_aarch64::processor::execution::El1Execution;
pub use metal_aarch64::processor::local::Registers as ProcessorRegisters;
pub use metal_aarch64::processor::startup::El1Startup;
pub use metal_aarch64::processor::terminal::El1Terminal;
/// # Safety
/// Read only on the actual boot processor with the native identity
/// controls admitted. Ordinary installation independently verifies it.
pub unsafe fn boot_processor() -> usize {
    unsafe { metal_aarch64::processor::local::affinity() }
}

/// Bind the default QEMU virt static operations in a final UEFI Image.
///
/// Expand once per Image. This selects providers, not the loader, resident
/// boot materials, runtime controller instances or hardware admission.
#[macro_export]
macro_rules! limen_qemu_aarch64_bind {
    () => {
        $crate::qemu::aarch64::limen_processor_registers!(
            $crate::qemu::aarch64::ProcessorRegisters
        );
        $crate::qemu::aarch64::limen_arm_startup!($crate::qemu::aarch64::El1Startup);
        $crate::qemu::aarch64::limen_arm_terminal!($crate::qemu::aarch64::El1Terminal);
        $crate::qemu::aarch64::limen_arm_execution!($crate::qemu::aarch64::El1Execution);
        $crate::qemu::aarch64::limen_cache_publication!($crate::qemu::aarch64::CacheMaintenance);
        $crate::qemu::aarch64::limen_device_barrier!($crate::qemu::aarch64::DeviceBarrier);
        $crate::qemu::aarch64::limen_arm_translation!($crate::qemu::aarch64::MmuRegisters);
        $crate::qemu::aarch64::limen_gic_cpu_registers!($crate::qemu::aarch64::GicCpuRegisters);
        $crate::qemu::aarch64::limen_virtual_comparator!($crate::qemu::aarch64::VirtualComparator);
    };
}
