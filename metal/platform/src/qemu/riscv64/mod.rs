//! RV64 virt image placement for the SBI handoff.

mod placement;
pub use crate::limen_qemu_riscv64_bind as bind;
#[doc(hidden)]
pub use metal::interrupt::assembly::limen_supervisor_interrupts;
#[doc(hidden)]
pub use metal::memory::access::assembly::{limen_device_barrier, limen_instruction_publication};
#[doc(hidden)]
pub use metal::memory::mmu::assembly::limen_riscv_translation;
#[doc(hidden)]
pub use metal::processor::assembly::{
    limen_processor_registers, limen_riscv_execution, limen_riscv_startup, limen_riscv_terminal,
};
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

/// Bind the default static operations in a final RV64 virt Image.
/// The translation and supervisor-line providers may be selected independently.
///
/// Expand once per Image. Entry, Major material, comparator selection and
/// runtime controller admission are separate.
#[macro_export]
macro_rules! limen_qemu_riscv64_bind {
    () => {
        $crate::qemu::riscv64::bind!(
            translation: $crate::qemu::riscv64::MmuRegisters,
            interrupt: $crate::qemu::riscv64::SupervisorRegisters,
        );
    };
    (translation: $translation:ty $(,)?) => {
        $crate::qemu::riscv64::bind!(
            translation: $translation,
            interrupt: $crate::qemu::riscv64::SupervisorRegisters,
        );
    };
    (interrupt: $lines:ty $(,)?) => {
        $crate::qemu::riscv64::bind!(
            translation: $crate::qemu::riscv64::MmuRegisters,
            interrupt: $lines,
        );
    };
    (interrupt: $lines:ty, translation: $translation:ty $(,)?) => {
        $crate::qemu::riscv64::bind!(translation: $translation, interrupt: $lines);
    };
    (translation: $translation:ty, interrupt: $lines:ty $(,)?) => {
        $crate::qemu::riscv64::limen_riscv_execution!($crate::qemu::riscv64::SupervisorExecution);
        $crate::qemu::riscv64::limen_supervisor_interrupts!($lines);
        $crate::qemu::riscv64::limen_instruction_publication!(
            $crate::qemu::riscv64::ImagePublication
        );
        $crate::qemu::riscv64::limen_device_barrier!($crate::qemu::riscv64::DeviceBarrier);
        $crate::qemu::riscv64::limen_processor_registers!(
            $crate::qemu::riscv64::ProcessorRegisters
        );
        $crate::qemu::riscv64::limen_riscv_translation!($translation);
        $crate::qemu::riscv64::limen_riscv_startup!($crate::qemu::riscv64::SupervisorStartup);
        $crate::qemu::riscv64::limen_riscv_terminal!($crate::qemu::riscv64::SupervisorTerminal);
    };
}
