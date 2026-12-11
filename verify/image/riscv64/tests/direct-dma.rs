#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;

#[path = "../../../../server/tests/metal/platform/direct_dma.rs"]
mod scenario;

guest::entry! {
    platform: platform::Platform::native(1).device(platform::Device::Edu {
        slot: 6, function: 0, dma_mask: platform::DmaMask::Full32,
    }),
    // The actual submission gate, pooled Node, independent Holding and Edge
    // Pool replace the old resident control lock; the original stack stays.
    major: (96 * 1024, 14 + 3),
    test: |boot| { scenario::check(&boot); },
}
