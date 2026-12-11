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
limen_server::limen_processor_registers!(metal_platform::uefi::ProcessorRegisters);
#[cfg(all(target_os = "uefi", target_arch = "aarch64"))]
limen_server::limen_arm_startup!(metal_platform::uefi::El1Startup);
#[cfg(all(target_os = "uefi", target_arch = "aarch64"))]
limen_server::limen_arm_terminal!(metal_platform::uefi::El1Terminal);
#[cfg(all(target_os = "uefi", target_arch = "aarch64"))]
limen_server::limen_arm_execution!(metal_platform::uefi::El1Execution);
#[cfg(all(target_os = "uefi", target_arch = "x86_64"))]
limen_server::limen_x86_startup!(metal_platform::uefi::LongModeStartup);
#[cfg(all(target_os = "uefi", target_arch = "x86_64"))]
limen_server::limen_x86_terminal!(metal_platform::uefi::LongModeTerminal);
#[cfg(all(target_os = "uefi", target_arch = "x86_64"))]
limen_server::limen_x86_execution!(metal_platform::uefi::LongModeExecution);
#[cfg(target_os = "uefi")]
limen_server::limen_mmu_maintenance!(metal_platform::uefi::MmuRegisters);
#[cfg(all(target_os = "uefi", target_arch = "x86_64"))]
limen_server::limen_mmu_root!(metal_platform::uefi::MmuRegisters);
#[cfg(all(target_os = "uefi", target_arch = "x86_64"))]
limen_server::limen_x86_translation!(metal_platform::uefi::MmuRegisters);
#[cfg(all(target_os = "uefi", target_arch = "x86_64"))]
limen_server::limen_xapic_registers!(metal_platform::uefi::XapicRegisters);
#[cfg(all(target_os = "uefi", target_arch = "aarch64"))]
limen_server::limen_cache_publication!(metal_platform::uefi::CacheMaintenance);
#[cfg(all(target_os = "uefi", target_arch = "aarch64"))]
limen_server::limen_device_barrier!(metal_platform::uefi::DeviceBarrier);
#[cfg(all(target_os = "uefi", target_arch = "aarch64"))]
limen_server::limen_arm_translation!(metal_platform::uefi::MmuRegisters);
#[cfg(all(target_os = "uefi", target_arch = "aarch64"))]
limen_server::limen_gic_cpu_registers!(metal_platform::uefi::GicCpuRegisters);
#[cfg(all(target_os = "uefi", target_arch = "aarch64"))]
limen_server::limen_virtual_comparator!(metal_platform::uefi::VirtualComparator);

#[cfg(target_os = "uefi")]
#[uefi::entry]
fn main() -> uefi::Status {
    retention::load()
}

#[cfg(target_os = "uefi")]
#[unsafe(no_mangle)]
extern "Rust" fn limen_platform_ready(boot: guest::Boot<'_>) -> ! {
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
