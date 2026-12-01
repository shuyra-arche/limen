#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;

#[path = "../../../../tests/metal/memory/mmu/riscv64/internal/owned/mod.rs"]
mod native;

guest::entry! {
    platform: platform::Platform {
        iommu: platform::Iommu::Riscv,
        ..platform::Platform::native(3)
    }.device(platform::Device::Edu { slot: 6, function: 0, dma_mask: platform::DmaMask::Full32 })
    .device(platform::Device::Edu { slot: 7, function: 0, dma_mask: platform::DmaMask::Full32 }),
    // The Debug owned-root scenario now includes a second Cell and a
    // nested maintenance-copy fixture. Its previous 64 KiB image stack
    // timed out during ordinary Mapping. Provision a separate larger
    // bound and retain phase diagnostics; the timeout's cause is not
    // established. Recoverable founding publication needs fourteen actual Turn nodes.
    major: (128 * 1024, 14),
    test: |mut boot| {
        native::check(&mut boot);
    },
}
