#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;

#[path = "../../../../tests/entry/boot/uefi/nest.rs"]
mod native;

guest::entry! {
    platform: platform::Platform::native(4),
    prepare: native::prepare,
    // The Debug Recoverable scenario reached its native assertions
    // and then tripped the 96 KiB major-stack guard. Admit its own larger
    // stack and fourteen actual Turn nodes for Recoverable publication.
    major: (128 * 1024, 14),
    test: |boot| {
        native::check(boot, guest::finish)
    },
}
