#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;

#[path = "../../../../server/tests/entry/boot/uefi/peer_unit.rs"]
mod native;

guest::entry! {
    platform: platform::Platform::native(2),
    prepare: native::reserve,
    major: (128 * 1024, 22),
    test: |boot| native::check(boot),
}
