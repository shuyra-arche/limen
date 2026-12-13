//! Native providers for QEMU virt.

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
