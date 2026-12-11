#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;

#[path = "../../../../server/tests/basis/execution/deadline.rs"]
mod native;

guest::entry! {
    platform: platform::Platform {
        sstc: platform::Setting::On,
        ..platform::Platform::native(1)
    },
    // The maximum finite Wait joins 32 Tick owners, Unit, Room, Tock
    // and Sign. Keep the existing stack budget; supply the actual 36 nodes.
    major: (32 * 1024, 36),
    test: |boot| {
        native::check(boot, None, guest::finish)
    },
}
