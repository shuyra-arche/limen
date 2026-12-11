#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;

#[path = "../../../../server/tests/basis/execution/aarch64_fund.rs"]
mod native;

guest::entry! {
    platform: platform::Platform {
        serial: platform::Serial::Second,
        // UEFI virt discovery verifies a separate PSCI minor candidate.
        // The scenario admits only the major as a Fund participant.
        ..platform::Platform::native(4)
    },
    test: |boot| {
        native::check(boot, guest::finish)
    },
}
