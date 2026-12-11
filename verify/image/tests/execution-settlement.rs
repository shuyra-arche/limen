#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;

#[path = "../../../server/tests/basis/execution/lifecycle/settlement.rs"]
mod settlement;

guest::entry! {
    platform: platform::Platform::native(1),
    major: (32 * 1024, settlement::NODES),
    test: |boot| { settlement::check(boot); },
}
