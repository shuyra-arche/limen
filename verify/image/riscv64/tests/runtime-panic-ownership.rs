#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

#[path = "../../../../server/tests/metal/processor/execution/runtime_terminal/ownership.rs"]
mod scenario;

guest::entry! {
    platform: guest::platform::Platform::native(2),
    test: scenario::check,
}
