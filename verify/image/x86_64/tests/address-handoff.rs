#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;

const ROOT_ROUND_TRIP: bool = false;

const PRIVATE_STACK_HANDOFF: bool = false;

#[path = "../../../../server/tests/entry/boot/uefi/address/mod.rs"]
mod address;

guest::entry! {
    platform: platform::Platform::native(1),
    prepare: address::reserve,
    major: (96 * 1024, 16),
    test: |boot| address::check(boot),
}
