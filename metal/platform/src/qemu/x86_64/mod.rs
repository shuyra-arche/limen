//! Native providers for QEMU q35.

pub use crate::limen_qemu_x86_64_bind as bind;
#[doc(hidden)]
pub use metal::memory::access::assembly::{limen_device_barrier, limen_instruction_publication};
#[doc(hidden)]
pub use metal::memory::mmu::assembly::limen_x86_translation;
#[doc(hidden)]
pub use metal::processor::assembly::{
    limen_processor_registers, limen_x86_execution, limen_x86_startup, limen_x86_terminal,
};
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

/// Bind the default QEMU q35 static operations in a final UEFI Image.
///
/// Expand once per Image. This selects providers, not the loader, resident
/// boot materials, runtime controller instances or hardware admission.
#[macro_export]
macro_rules! limen_qemu_x86_64_bind {
    () => {
        $crate::qemu::x86_64::limen_processor_registers!($crate::qemu::x86_64::ProcessorRegisters);
        $crate::qemu::x86_64::limen_x86_startup!($crate::qemu::x86_64::LongModeStartup);
        $crate::qemu::x86_64::limen_x86_terminal!($crate::qemu::x86_64::LongModeTerminal);
        $crate::qemu::x86_64::limen_x86_execution!($crate::qemu::x86_64::LongModeExecution);
        $crate::qemu::x86_64::limen_x86_translation!($crate::qemu::x86_64::MmuRegisters);
        $crate::qemu::x86_64::limen_instruction_publication!(
            $crate::qemu::x86_64::ImagePublication
        );
        $crate::qemu::x86_64::limen_xapic_registers!($crate::qemu::x86_64::XapicRegisters);
        $crate::qemu::x86_64::limen_device_barrier!($crate::qemu::x86_64::DeviceBarrier);
    };
}
