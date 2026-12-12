#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;

const PRIVATE_STACK_HANDOFF: bool = false;
const ROOT_ROUND_TRIP: bool = false;

#[path = "../../../../server/tests/entry/boot/uefi/address/mod.rs"]
#[allow(dead_code)] // Shares the original PE mapping helpers with the address guests.
mod address;
#[path = "../../../../server/tests/entry/boot/uefi/address/production/mod.rs"]
mod production;

guest::entry! {
    platform: platform::Platform::native(2),
    prepare: production::reserve,
    major: (metal::processor::treaty::stack::MAJOR, 32),
    test: |boot| production::check(boot),
}
