#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;

#[path = "../../../entry/boot/uefi/nest.rs"]
mod native;

guest::entry! {
    platform: platform::Platform::native(4),
    prepare: native::prepare,
    // The Debug nest image's actual memory scenario overflowed the
    // former 64 KiB major stack (original guard diagnostic). Select its
    // own stack bound and thirteen actual Turn nodes for Recoverable publication.
    major: (96 * 1024, 13),
    test: |boot| {
        native::check(boot, guest::finish)
    },
}
