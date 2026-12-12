#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;

#[path = "../../../../server/tests/metal/interrupt/aarch64/gic/native/mod.rs"]
mod native;

#[path = "../../../../server/tests/metal/processor/execution/runtime_terminal/arm_guest.rs"]
mod terminal;

static CASES: guest::Cases = guest::Cases::new(&["early-el1", "sp-el1", "sp-el0"]);

guest::entry! {
    platform: platform::Platform {
        serial: platform::Serial::Second,
        ..platform::Platform::native(4)
    },
    prepare: || CASES.prepare(),
    test: |boot| {
        assert_ne!(uefi_fixture::target(), uefi_fixture::processor());
        match CASES.selected() {
            Some("early-el1") => terminal::check(false, false),
            Some("sp-el1") => terminal::check(false, true),
            Some("sp-el0") => terminal::check(true, true),
            Some(_) => panic!("unknown EL1 terminal observation"),
            None => {}
        }
        native::check(boot, platform::Vector::Default);
    },
}
