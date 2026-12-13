//! Native providers for QEMU q35.

// This QEMU machine supplies coherent Normal RAM for executable storage.
pub use metal_x86_64::cache::CoherentRam as ImagePublication;
pub use metal_x86_64::chrono::Tsc as CounterRegister;
pub use metal_x86_64::device::Barrier as DeviceBarrier;
pub use metal_x86_64::interrupt::xapic::LocalRegisters as XapicRegisters;
pub use metal_x86_64::limen_xapic_registers;
pub use metal_x86_64::mmu::Translation as MmuRegisters;
pub use metal_x86_64::processor::Native as ProcessorMasking;
pub use metal_x86_64::processor::execution::LongModeExecution;
pub use metal_x86_64::processor::local::Registers as ProcessorRegisters;
pub use metal_x86_64::processor::startup::LongModeStartup;
pub use metal_x86_64::processor::terminal::LongModeTerminal;
/// # Safety
/// Read only on the actual boot processor with the native identity
/// controls admitted. Ordinary installation independently verifies it.
pub unsafe fn boot_processor() -> usize {
    metal_x86_64::processor::local::initial_apic_id()
}
