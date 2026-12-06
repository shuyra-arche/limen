#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;

#[path = "../../../../tests/basis/execution/deadline.rs"]
mod native;

guest::entry! {
    platform: platform::Platform {
        aclint: true,
        sstc: platform::Setting::Off,
        ..platform::Platform::native(1)
    },
    // The mixed wait includes the separate Copy Holding and pooled Node,
    // the original Unit Holding and Node, and their common Edge supply.
    major: (32 * 1024, 16),
    test: |boot| {
        let service = boot.sbi_services().timer().unwrap().expect("SBI TIME");
        native::check(boot, Some(service), guest::finish)
    },
}
