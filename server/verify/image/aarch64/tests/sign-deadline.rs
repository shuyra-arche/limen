#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;

#[path = "../../../../tests/basis/execution/aarch64_deadline.rs"]
mod native;

guest::entry! {
    platform: platform::Platform {
        serial: platform::Serial::Second,
        ..platform::Platform::native(4)
    },
    // A hosted Copy grant adds its original Cage Origin to the joint Turn.
    major: (32 * 1024, 11),
    test: |boot| {
        native::check(boot, guest::finish)
    },
}
