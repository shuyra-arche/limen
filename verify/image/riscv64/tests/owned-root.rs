#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;

const HIGH_PEER_STACK: bool = false;

const PEER_UNIT_SWITCH: bool = false;

const ROOT_ROUND_TRIP: bool = false;

#[path = "../../../../server/tests/metal/memory/mmu/riscv64/internal/owned/mod.rs"]
mod native;

#[path = "../../../../server/benches/metal/machine/stack.rs"]
mod stack;

guest::entry! {
    platform: platform::Platform {
        iommu: platform::Iommu::Riscv,
        ..platform::Platform::native(4)
    }.device(platform::Device::Edu { slot: 6, function: 0, dma_mask: platform::DmaMask::Full32 })
    .device(platform::Device::Edu { slot: 7, function: 0, dma_mask: platform::DmaMask::Full32 }),
    // The nested Debug recovery and maintenance fixtures used all but 464
    // bytes of the original 128 KiB major stack in a native high-water check.
    // The separate resident Pager Unit has its own prepaid stack.
    // A shared Candidate needs 19 distinct nodes. Shared recovery Protect
    // also joins four resource Turns (Nest, qualification, Cell, preparation),
    // seven for the Recovery source (Flat, two receiver/Node pairs, Origin,
    // Edge Pool), four for the Pager and Reserve branches (three resident
    // records and their common Nest Origin), and five for the old/new physical
    // grants (two Nodes, one holding, common Cell Origin and Edge Pool).
    // The ordinary two-sided Copy joins five resources, a depth-four
    // Flat path (seven Turns), a shallow Flat path and two Cell roots
    // (three additional Turns each; all share the same Edge Pool).
    // Fund the 21 distinct participants without enlarging the stack.
    major: (192 * 1024, 21),
    test: |mut boot| {
        let watermark = option_env!("LIMEN_MEMORY_MEASUREMENT")
            .map(|_| unsafe { stack::Watermark::paint(boot.stack_range()) });
        native::check::<false, false>(&mut boot);
        if let Some(watermark) = watermark {
            watermark.report("owned-root");
        }
    },
}
