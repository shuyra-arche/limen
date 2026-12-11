#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;

use uefi_fixture as fixture;

type ExternalFormat = limen_server::metal::memory::mmu::external::vtd::translation::Format;
#[path = "../../../../server/tests/metal/memory/mmu/external_context.rs"]
mod external_context;
#[path = "../../../../server/tests/metal/memory/mmu/x86_64/external/vtd/native/mod.rs"]
mod native;

guest::entry! {
    platform: platform::Platform {
        iommu: platform::Iommu::Vtd,
        ..platform::Platform::native(4)
    }
    .device(platform::Device::Edu {
        slot: 6,
        function: 0,
        dma_mask: platform::DmaMask::Default,
    })
    .device(platform::Device::Edu {
        slot: 7,
        function: 0,
        dma_mask: platform::DmaMask::Default,
    }),
    prepare: || {
        fixture::q35::calibrate()?;
        external_context::prepare()
    },
    // Management and Context each join an independent holding and Edge
    // Pool. Their pooled Nodes replace the resident records; the Nest
    // Origin is shared. Keep the original stack and fund both paths.
    major: (128 * 1024, 14 + 2 + 2),
    test: |boot| {
        // The native scenario consumes this boot admission once. There is no
        // independently collected case sharing its device state.
        native::check(boot);
    },
}
