//! Link-only probe of the original MappedRange writer consumer.
//! The retained entry is not a firmware ABI and must never be executed;
//! it requires an already valid mapping supplied by a caller.
#![no_std]
#![no_main]

use core::panic::PanicInfo;
use metal::memory::access::treaty::ram::MappedRange;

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
