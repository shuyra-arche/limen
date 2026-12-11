#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;

#[path = "../../../../server/tests/metal/interrupt/x86_64/external/ioapic/native/mod.rs"]
mod native;

guest::entry! {
    platform: platform::Platform {
        serial: platform::Serial::Isa,
        ..platform::Platform::native(4)
    },
    test: |boot| {
        assert_eq!(limen_server::metal::sync::treaty::turn_capacity(), Some(5));
        native::check(boot);
    },
}
