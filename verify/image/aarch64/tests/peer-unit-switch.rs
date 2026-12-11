#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;

const PRIVATE_STACK_HANDOFF: bool = false;
const LOWER_HANDOFF: bool = true;

#[path = "../../../../server/tests/entry/boot/uefi/address/mod.rs"]
mod address;

guest::entry! {
    platform: platform::Platform::native(2),
    prepare: address::reserve,
    major: (128 * 1024, 22),
    test: |boot| address::check_peer_unit(boot),
}
