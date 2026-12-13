#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;
use metal_riscv64::processor::execution::component::Floating;

#[path = "../../../../server/tests/basis/execution/extension_irq.rs"]
mod native;

guest::entry! {
    platform: platform::Platform {
        sstc: platform::Setting::On,
        floating: platform::Floating::Single,
        ..platform::Platform::native(1)
    },
    test: |boot| {
        native::check(boot, Floating::Single, None, guest::finish)
    },
}
