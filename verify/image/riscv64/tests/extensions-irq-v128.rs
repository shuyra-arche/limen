#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;
use limen_server::metal::processor::treaty::extension::Floating;

#[path = "../../../../server/tests/basis/execution/extension_irq.rs"]
mod native;

guest::entry! {
    platform: platform::Platform {
        sstc: platform::Setting::On,
        vector: platform::Vector::V128,
        ..platform::Platform::native(1)
    },
    test: |boot| {
        native::check(boot, Floating::Double, Some(16), guest::finish)
    },
}
