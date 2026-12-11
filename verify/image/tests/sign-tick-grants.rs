#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;

#[path = "../../../server/tests/basis/sign/tick_grants/mod.rs"]
mod grants;

guest::entry! {
    platform: platform::Platform::native(1),
    prepare: grants::prepare_uefi,
    major: (32 * 1024, 36),
    test: |boot| grants::check(boot),
}
