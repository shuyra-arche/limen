#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;
#[cfg(target_os = "uefi")]
use guest::scenario as harness;

#[cfg(target_arch = "riscv64")]
#[path = "../../../../server/tests/metal/module/retirement/mod.rs"]
mod retirement;

#[cfg(target_arch = "riscv64")]
guest::entry! {
    platform: platform::Platform::native(2),
    test: |boot| {
        assert!(boot.riscv_cpus().cpu(2).is_none());
        retirement::check(boot);
    },
}

// Strict NX requires a dedicated UEFI loader and pre-admission diagnostics.
// It shares the platform record and completion, not the standard loader.
#[cfg(target_os = "uefi")]
#[path = "../../../../server/tests/metal/module/retention/mod.rs"]
mod retention;

#[cfg(target_arch = "aarch64")]
const FIRMWARE: platform::Firmware = platform::Firmware::AavmfStrictNx;
#[cfg(target_arch = "x86_64")]
const FIRMWARE: platform::Firmware = platform::Firmware::OvmfStrictNx;

#[cfg(target_os = "uefi")]
guest::declare!(platform::Platform {
    firmware: FIRMWARE,
    ..platform::Platform::native(1)
});

#[cfg(target_os = "uefi")]
metal::processor::assembly::limen_processor_registers!(
    metal_platform::qemu::machine::ProcessorRegisters
);
#[cfg(all(target_os = "uefi", target_arch = "aarch64"))]
metal::processor::assembly::limen_arm_startup!(metal_platform::qemu::machine::El1Startup);
#[cfg(all(target_os = "uefi", target_arch = "aarch64"))]
metal::processor::assembly::limen_arm_terminal!(metal_platform::qemu::machine::El1Terminal);
#[cfg(all(target_os = "uefi", target_arch = "aarch64"))]
metal::processor::assembly::limen_arm_execution!(metal_platform::qemu::machine::El1Execution);
#[cfg(all(target_os = "uefi", target_arch = "x86_64"))]
metal::processor::assembly::limen_x86_startup!(metal_platform::qemu::machine::LongModeStartup);
#[cfg(all(target_os = "uefi", target_arch = "x86_64"))]
metal::processor::assembly::limen_x86_terminal!(metal_platform::qemu::machine::LongModeTerminal);
#[cfg(all(target_os = "uefi", target_arch = "x86_64"))]
metal::processor::assembly::limen_x86_execution!(metal_platform::qemu::machine::LongModeExecution);
#[cfg(all(target_os = "uefi", target_arch = "x86_64"))]
metal::memory::mmu::assembly::limen_x86_translation!(metal_platform::qemu::machine::MmuRegisters);
#[cfg(all(target_os = "uefi", target_arch = "x86_64"))]
metal::memory::access::assembly::limen_instruction_publication!(
    metal_platform::qemu::machine::ImagePublication
);
#[cfg(all(target_os = "uefi", target_arch = "x86_64"))]
metal_platform::qemu::machine::limen_xapic_registers!(
    metal_platform::qemu::machine::XapicRegisters
);
#[cfg(all(target_os = "uefi", target_arch = "aarch64"))]
metal::memory::access::assembly::limen_cache_publication!(
    metal_platform::qemu::machine::CacheMaintenance
);
#[cfg(target_os = "uefi")]
metal::memory::access::assembly::limen_device_barrier!(
    metal_platform::qemu::machine::DeviceBarrier
);
#[cfg(all(target_os = "uefi", target_arch = "aarch64"))]
metal::memory::mmu::assembly::limen_arm_translation!(metal_platform::qemu::machine::MmuRegisters);
#[cfg(all(target_os = "uefi", target_arch = "aarch64"))]
metal_platform::qemu::machine::limen_gic_cpu_registers!(
    metal_platform::qemu::machine::GicCpuRegisters
);
#[cfg(all(target_os = "uefi", target_arch = "aarch64"))]
metal_platform::qemu::machine::limen_virtual_comparator!(
    metal_platform::qemu::machine::VirtualComparator
);

#[cfg(target_os = "uefi")]
#[uefi::entry]
fn main() -> uefi::Status {
    retention::load()
}

#[cfg(target_os = "uefi")]
fn receive(admission: metal::boot::treaty::Admission<'_>) -> ! {
    let boot = guest::Boot::from_major(admission);
    collected();
    retention::check(boot);
    guest::finish()
}

#[cfg(target_os = "uefi")]
#[panic_handler]
fn panic(info: &core::panic::PanicInfo<'_>) -> ! {
    retention::report(info);
    guest::fail()
}
