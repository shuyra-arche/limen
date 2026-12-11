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

guest::entry! {
    platform: platform::Platform::native(2),
    major: (192 * 1024, 21),
    test: |mut boot| native::check::<true, false>(&mut boot),
}
