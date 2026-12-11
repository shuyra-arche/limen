#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

#[path = "../../../server/tests/basis/flat/conversion_capacity.rs"]
mod native;

guest::entry! {
    platform: guest::platform::Platform::native(1),
    prepare: native::prepare,
    major: (2 * 1024 * 1024, 234),
    test: |boot| native::check(&boot),
}
