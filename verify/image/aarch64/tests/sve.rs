#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;

#[path = "../../../../server/tests/metal/interrupt/aarch64/gic/native/mod.rs"]
mod native;

guest::entry! {
    platform: platform::Platform {
        vector: platform::Vector::Sve128,
        serial: platform::Serial::Second,
        ..platform::Platform::native(4)
    },
    test: |boot| {
        native::check(boot, platform::Vector::Sve128);
    },
}
