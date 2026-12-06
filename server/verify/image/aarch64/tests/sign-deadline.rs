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
    // the original Unit Holding and Node, and their common Edge supply.
    major: (32 * 1024, 16),
    test: |boot| {
        native::check(boot, guest::finish)
    },
}
