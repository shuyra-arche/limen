//! Link-only probe of the original MappedRange writer consumer.
//! The retained entry is not a firmware ABI and must never be executed;
//! it requires an already valid mapping supplied by a caller.
#![no_std]
#![no_main]

use core::panic::PanicInfo;
use metal::memory::access::treaty::ram::MappedRange;
#[cfg(target_os = "uefi")]
use metal_platform::qemu::machine;

// COFF linkers retain references from the selected native archives even
// when the retained entry consumes only the writer. Supply the original
// non-writer operation tables identically in both link probes. Do not
// substitute stub tables, or call any of these native operations.
#[cfg(target_os = "uefi")]
machine::limen_processor_registers!(machine::ProcessorRegisters);
#[cfg(target_os = "uefi")]
machine::limen_device_barrier!(machine::DeviceBarrier);

#[cfg(target_arch = "aarch64")]
machine::limen_arm_startup!(machine::El1Startup);
#[cfg(target_arch = "aarch64")]
machine::limen_arm_terminal!(machine::El1Terminal);
#[cfg(target_arch = "aarch64")]
machine::limen_arm_execution!(machine::El1Execution);
#[cfg(target_arch = "aarch64")]
machine::limen_arm_translation!(machine::MmuRegisters);
#[cfg(target_arch = "aarch64")]
machine::limen_gic_cpu_registers!(machine::GicCpuRegisters);
#[cfg(target_arch = "aarch64")]
machine::limen_virtual_comparator!(machine::VirtualComparator);

// The full cache macro also defines the writer. Keep only the actual
// cache operation table here, so the two controls differ by the writer.
#[cfg(target_arch = "aarch64")]
#[unsafe(no_mangle)]
static LIMEN_CACHE_PUBLICATION: metal::memory::cache::PublicationSet =
    metal::memory::cache::PublicationSet::new::<machine::CacheMaintenance>();

#[cfg(target_arch = "x86_64")]
machine::limen_x86_startup!(machine::LongModeStartup);
#[cfg(target_arch = "x86_64")]
machine::limen_x86_terminal!(machine::LongModeTerminal);
#[cfg(target_arch = "x86_64")]
machine::limen_x86_execution!(machine::LongModeExecution);
#[cfg(target_arch = "x86_64")]
machine::limen_x86_translation!(machine::MmuRegisters);
#[cfg(target_arch = "x86_64")]
machine::limen_xapic_registers!(machine::XapicRegisters);

#[cfg(all(probe = "bound", target_arch = "aarch64"))]
metal::memory::access::assembly::limen_instruction_publication!(
    metal_platform::qemu::machine::CacheMaintenance
);
#[cfg(all(probe = "bound", any(target_arch = "riscv64", target_arch = "x86_64")))]
metal::memory::access::assembly::limen_instruction_publication!(
    metal_platform::qemu::machine::ImagePublication
);

#[cfg_attr(target_os = "uefi", unsafe(export_name = "efi_main"))]
#[cfg_attr(target_os = "none", unsafe(export_name = "_start"))]
pub fn retained_consumer(mapping: &mut MappedRange<'_>) -> ! {
    mapping.publish_image();
    loop {
        core::hint::spin_loop();
    }
}

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    loop {
        core::hint::spin_loop();
    }
}
