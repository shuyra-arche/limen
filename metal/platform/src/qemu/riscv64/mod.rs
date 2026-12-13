//! RV64 virt image placement for the SBI handoff.

mod placement;
// This QEMU machine supplies coherent Normal RAM for executable storage.
pub use metal_riscv64::cache::CoherentRam as ImagePublication;
pub use metal_riscv64::chrono::Time as CounterRegister;
pub use metal_riscv64::device::Barrier as DeviceBarrier;
pub use metal_riscv64::firmware::SupervisorEcall as SbiTransport;
pub use metal_riscv64::interrupt::Supervisor as SupervisorRegisters;
pub use metal_riscv64::interrupt::timer::Sstc as SstcRegisters;
pub use metal_riscv64::mmu::Translation as MmuRegisters;
pub use metal_riscv64::processor::Native as ProcessorMasking;
pub use metal_riscv64::processor::execution::SupervisorExecution;
pub use metal_riscv64::processor::local::Registers as ProcessorRegisters;
pub use metal_riscv64::processor::{startup::SupervisorStartup, terminal::SupervisorTerminal};
pub use metal_riscv64::rv64_sbi_entry;
pub use placement::{DTB_WINDOW_END, IMAGE_LOAD};

#[cfg(feature = "riscv64-virt-aplic")]
pub mod virt_aplic;
#[cfg(feature = "riscv64-virt-plic")]
pub mod virt_plic;

#[derive(Clone, Copy)]
pub enum ExternalInterrupt {
    Plic,
    Aplic,
}

/// The interrupt and comparator wiring provided to a virt Image.
/// The executing image still qualifies the actual firmware description.
#[derive(Clone, Copy)]
pub struct InterruptWiring {
    pub external: ExternalInterrupt,
    pub aclint: bool,
    pub sstc: bool,
}
