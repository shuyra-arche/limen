#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;

#[path = "../../../../server/tests/basis/execution/aarch64_deadline.rs"]
mod native;

guest::entry! {
    platform: platform::Platform {
        serial: platform::Serial::Second,
        ..platform::Platform::native(4)
    },
    prepare: native::prepare_uefi,
    // The maximum finite Wait joins 32 Tick owners, Unit, Room, Tock
    // and Sign. Keep the existing stack budget; supply the actual 36 nodes.
    major: (32 * 1024, 36),
    test: |boot| {
        native::check(boot, guest::finish)
    },
}
