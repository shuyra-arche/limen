//! RV64 virt image placement for the SBI handoff.

pub const IMAGE_LOAD: usize = 0x8020_0000;
pub const DTB_WINDOW_END: usize = 0x8800_0000;
#[cfg(all(target_arch = "riscv64", target_os = "none"))]
pub use metal_riscv64::chrono::Time as CounterRegister;
#[cfg(all(target_arch = "riscv64", target_os = "none"))]
pub use metal_riscv64::firmware::SupervisorEcall as SbiTransport;
#[cfg(all(target_arch = "riscv64", target_os = "none"))]
pub use metal_riscv64::mmu::Translation as MmuRegisters;
#[cfg(all(target_arch = "riscv64", target_os = "none"))]
pub use metal_riscv64::processor::Native as ProcessorMasking;
#[cfg(all(target_arch = "riscv64", target_os = "none"))]
pub use metal_riscv64::processor::local::Registers as ProcessorRegisters;
