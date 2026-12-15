#![no_std]
#![no_main]
#![feature(custom_test_frameworks, used_with_arg)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

#[path = "../../../../server/tests/metal/processor/execution/runtime_terminal/secondary.rs"]
mod scenario;

guest::entry! {
    platform: guest::platform::Platform::native(2),
    major: (metal::processor::treaty::stack::BOOT, 5),
    test: scenario::check,
}
