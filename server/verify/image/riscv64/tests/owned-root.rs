#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;

#[path = "../../../../tests/metal/memory/mmu/riscv64/internal/owned/mod.rs"]
mod native;

#[path = "../../../../benches/metal/machine/stack.rs"]
mod stack;

guest::entry! {
    platform: platform::Platform {
        iommu: platform::Iommu::Riscv,
        ..platform::Platform::native(3)
    }.device(platform::Device::Edu { slot: 6, function: 0, dma_mask: platform::DmaMask::Full32 })
    .device(platform::Device::Edu { slot: 7, function: 0, dma_mask: platform::DmaMask::Full32 }),
    // The nested Debug recovery and maintenance fixtures used all but 464
    // bytes of the original 128 KiB major stack in a native high-water check.
    // The separate resident Pager Unit has its own prepaid stack.
    // Ten receivers, issuer, record Pool, Flat, content, Cage, custody,
    // Origin and retirement owner require eighteen distinct Turn nodes.
    major: (192 * 1024, 18),
    test: |mut boot| {
        let watermark = option_env!("LIMEN_MEMORY_MEASUREMENT")
            .map(|_| unsafe { stack::Watermark::paint(boot.stack_range()) });
        native::check(&mut boot);
        if let Some(watermark) = watermark {
            watermark.report("owned-root");
        }
    },
}
