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
    // The nested Debug recovery and maintenance fixtures used all but 464
    // bytes of the original 128 KiB major stack in a native high-water check.
    // The separate resident Pager Unit has its own prepaid stack.
    major: (192 * 1024, 14),
    test: |mut boot| {
        native::check(&mut boot);
    },
}
