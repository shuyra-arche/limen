//! RV64 virt image placement for the SBI handoff.

pub const IMAGE_LOAD: usize = 0x8020_0000;
pub const DTB_WINDOW_END: usize = 0x8800_0000;
#[cfg(all(target_arch = "riscv64", target_os = "none"))]
pub use metal_riscv64::chrono::Time as CounterRegister;
#[cfg(all(target_arch = "riscv64", target_os = "none"))]
pub use metal_riscv64::device::Barrier as DeviceBarrier;
#[cfg(all(target_arch = "riscv64", target_os = "none"))]
pub use metal_riscv64::firmware::SupervisorEcall as SbiTransport;
#[cfg(all(target_arch = "riscv64", target_os = "none"))]
pub use metal_riscv64::interrupt::Supervisor as SupervisorRegisters;
#[cfg(all(target_arch = "riscv64", target_os = "none"))]
pub use metal_riscv64::mmu::Translation as MmuRegisters;
#[cfg(all(target_arch = "riscv64", target_os = "none"))]
pub use metal_riscv64::processor::Native as ProcessorMasking;
#[cfg(all(target_arch = "riscv64", target_os = "none"))]
pub use metal_riscv64::processor::execution::SupervisorExecution;
#[cfg(all(target_arch = "riscv64", target_os = "none"))]
pub use metal_riscv64::processor::local::Registers as ProcessorRegisters;
#[cfg(all(target_arch = "riscv64", target_os = "none"))]
pub use metal_riscv64::processor::{startup::SupervisorStartup, terminal::SupervisorTerminal};
#[cfg(all(target_arch = "riscv64", target_os = "none"))]
pub use metal_riscv64::rv64_sbi_entry;

#[cfg(all(
    target_arch = "riscv64",
    target_os = "none",
    feature = "riscv64-virt-aplic"
))]
pub mod virt_aplic;
#[cfg(all(
    target_arch = "riscv64",
    target_os = "none",
    feature = "riscv64-virt-plic"
))]
pub mod virt_plic;

#[cfg(all(target_arch = "riscv64", target_os = "none"))]
#[derive(Clone, Copy)]
pub enum ExternalInterrupt {
    Plic,
    Aplic,
}

/// The interrupt and comparator wiring provided to a virt Image.
/// The executing image still qualifies the actual firmware description.
#[cfg(all(target_arch = "riscv64", target_os = "none"))]
#[derive(Clone, Copy)]
pub struct InterruptWiring {
    pub external: ExternalInterrupt,
    pub aclint: bool,
    pub sstc: bool,
}
