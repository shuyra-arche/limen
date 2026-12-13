//! Entry and measurement bindings for images using the private Server root.
#![no_std]

use core::{fmt::Write, panic::PanicInfo};
pub use guest_support::{Purpose, declare, platform, run, scenario};

mod input;
pub use input::Cases;
pub use limen_server::entry::boot::Boot;
#[cfg(limen_handoff = "uefi")]
#[doc(hidden)]
pub use metal::limen_processor_registers;
#[cfg(limen_handoff = "sbi")]
#[doc(hidden)]
pub use metal::limen_riscv_major;
#[cfg(limen_handoff = "sbi")]
pub use metal_platform::riscv64::CounterRegister;
#[cfg(limen_handoff = "sbi")]
#[doc(hidden)]
pub use metal_platform::riscv64::DeviceBarrier;
#[cfg(limen_handoff = "sbi")]
#[doc(hidden)]
pub use metal_platform::riscv64::MmuRegisters;
#[cfg(limen_handoff = "sbi")]
#[doc(hidden)]
pub use metal_platform::riscv64::ProcessorMasking;
#[cfg(limen_handoff = "sbi")]
#[doc(hidden)]
pub use metal_platform::riscv64::ProcessorRegisters;
#[cfg(limen_handoff = "sbi")]
#[doc(hidden)]
pub use metal_platform::riscv64::SbiTransport;
#[cfg(limen_handoff = "sbi")]
#[doc(hidden)]
pub use metal_platform::riscv64::SupervisorRegisters;
#[cfg(limen_handoff = "sbi")]
#[doc(hidden)]
pub use metal_platform::riscv64::{
    SupervisorExecution, SupervisorStartup, SupervisorTerminal, rv64_sbi_entry,
};
#[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
#[doc(hidden)]
pub use metal_platform::uefi::CacheMaintenance;
#[cfg(limen_handoff = "uefi")]
pub use metal_platform::uefi::CounterRegister;
#[cfg(limen_handoff = "uefi")]
#[doc(hidden)]
pub use metal_platform::uefi::DeviceBarrier;
#[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
#[doc(hidden)]
pub use metal_platform::uefi::El1Execution;
#[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
#[doc(hidden)]
pub use metal_platform::uefi::El1Startup;
#[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
#[doc(hidden)]
pub use metal_platform::uefi::El1Terminal;
#[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
#[doc(hidden)]
pub use metal_platform::uefi::GicCpuRegisters;
#[cfg(limen_handoff = "uefi")]
#[doc(hidden)]
pub use metal_platform::uefi::MmuRegisters;
#[cfg(limen_handoff = "uefi")]
#[doc(hidden)]
pub use metal_platform::uefi::ProcessorMasking;
#[cfg(limen_handoff = "uefi")]
#[doc(hidden)]
pub use metal_platform::uefi::ProcessorRegisters;
#[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
pub use metal_platform::uefi::PsciTransport;
#[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
#[doc(hidden)]
pub use metal_platform::uefi::VirtualComparator;
#[cfg(all(limen_handoff = "uefi", target_arch = "x86_64"))]
#[doc(hidden)]
pub use metal_platform::uefi::XapicRegisters;
#[cfg(all(limen_handoff = "uefi", target_arch = "x86_64"))]
#[doc(hidden)]
pub use metal_platform::uefi::{LongModeExecution, LongModeStartup, LongModeTerminal};
#[cfg(limen_handoff = "uefi")]
pub use uefi_fixture::load_major;

/// Local storage for the processor type selected by this image's Platform.
#[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi"))]
pub type LocalStorage<const N: usize> = metal::processor::treaty::ProcessorLocalStorage<
    limen_server::utils::sync::treaty::Supply<N>,
    ProcessorMasking,
>;

pub mod bench;
#[cfg(any(target_os = "uefi", all(target_arch = "riscv64", target_os = "none")))]
#[path = "../../../server/tests/basis/execution/resident.rs"]
pub mod execution;

pub fn finish() -> ! {
    guest_support::finish(true)
}

pub fn fail() -> ! {
    guest_support::finish(false)
}

pub fn reject(info: &PanicInfo<'_>) -> ! {
    if let Some(mut console) = metal::boot::treaty::console() {
        let _ = writeln!(console, "{info}");
    }
    fail()
}

mod entry;

#[cfg(all(target_os = "uefi", target_arch = "aarch64"))]
pub use metal_platform::uefi::limen_virtual_comparator;

#[cfg(all(target_os = "uefi", target_arch = "aarch64"))]
pub use metal_platform::uefi::limen_gic_cpu_registers;

#[cfg(all(target_os = "uefi", target_arch = "x86_64"))]
pub use metal_platform::uefi::limen_xapic_registers;
