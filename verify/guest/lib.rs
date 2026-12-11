//! Shared guest entry, machine declaration, and test completion.
#![no_std]

use core::{fmt::Write, panic::PanicInfo};

pub use limen_server::entry::boot::Boot;
#[cfg(limen_handoff = "uefi")]
#[doc(hidden)]
pub use limen_server::limen_processor_registers;
#[cfg(limen_handoff = "sbi")]
#[doc(hidden)]
pub use limen_server::limen_riscv_major;
#[cfg(limen_handoff = "sbi")]
pub use metal_platform::riscv64::CounterRegister;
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
#[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
#[doc(hidden)]
pub use metal_platform::uefi::CacheMaintenance;
#[cfg(limen_handoff = "uefi")]
pub use metal_platform::uefi::CounterRegister;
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
#[cfg(limen_handoff = "uefi")]
pub use uefi_fixture::load_major;

/// Local storage for the processor type selected by this image's Platform.
#[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi"))]
pub type LocalStorage<const N: usize> =
    limen_server::metal::processor::treaty::ProcessorLocalStorage<N, ProcessorMasking>;

pub mod bench;
#[cfg(any(target_os = "uefi", all(target_arch = "riscv64", target_os = "none")))]
#[path = "../../server/tests/basis/execution/resident.rs"]
pub mod execution;
mod machine;
mod outcome;
pub mod platform;
pub use platform::Purpose;

/// A stateful image has one explicit scenario, not independently collected cases.
pub fn scenario(tests: &[&dyn Fn()]) {
    assert!(tests.is_empty(), "scenario image contains collected cases");
}

/// Independent cases share the admitted initial machine, not mutable test state.
pub fn run(tests: &[&dyn Fn()]) {
    assert!(!tests.is_empty(), "compiler must collect at least one case");
    for test in tests {
        test();
    }
}

pub fn finish() -> ! {
    outcome::finish(true)
}

pub fn fail() -> ! {
    outcome::finish(false)
}

pub fn reject(info: &PanicInfo<'_>) -> ! {
    if let Some(mut console) = limen_server::metal::platform::boot::treaty::console() {
        let _ = writeln!(console, "{info}");
    }
    fail()
}

mod entry;
