#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;

#[path = "../../../tests/basis/unit/inspection.rs"]
mod inspection;

guest::entry! {
    platform: platform::Platform::native(1),
    major: (32 * 1024, 7),
    test: |boot| { inspection::check(boot); },
}
