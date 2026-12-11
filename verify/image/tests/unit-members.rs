#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;

#[path = "../../../server/tests/basis/unit/members.rs"]
mod members;

guest::entry! {
    platform: platform::Platform::native(1),
    prepare: members::prepare_uefi,
    major: (32 * 1024, 5),
    test: |boot| { members::check(boot); },
}
