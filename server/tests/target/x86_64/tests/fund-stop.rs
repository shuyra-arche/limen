#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;

#[path = "../../../basis/execution/x86_64_fund.rs"]
mod native;

guest::entry! {
    platform: platform::Platform {
        acceleration: platform::Acceleration::Kvm,
        ..platform::Platform::native(4)
    },
    test: |boot| {
        native::check(boot, guest::finish)
    },
}
