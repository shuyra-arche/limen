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
    prepare: native::prepare_uefi,
    // The mixed wait includes the separate Copy Holding and pooled Node,
    // its Edge supply, and the original Unit root.
    major: (32 * 1024, 14),
    test: |boot| {
        native::check(boot, guest::finish)
    },
}
