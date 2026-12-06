#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;
type ExternalFormat = limen_server::metal::memory::mmu::external::smmu::translation::Format;

#[path = "../../../../tests/metal/memory/mmu/external_context.rs"]
mod external_context;
#[path = "../../../../tests/metal/memory/mmu/aarch64/external/smmu/nest.rs"]
mod native;

guest::entry! {
    platform: platform::Platform {
        iommu: platform::Iommu::SmmuV3,
        ..platform::Platform::native(4)
    }
    .device(platform::Device::Edu {
        slot: 6,
        function: 0,
        dma_mask: platform::DmaMask::Full32,
    }),
    prepare: external_context::prepare,
    // The previous external Mapping budget of 14 now also protects the
    // independent Management holding and its actual Edge Pool. Its Node
    // replaces the resident record lock and its Origin is still shared.
    major: (128 * 1024, 14 + 2),
    test: |boot| native::check(boot),
}
