#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;
use metal_riscv64::processor::execution::component::Floating;

#[path = "../../../../server/tests/metal/processor/execution/registers/riscv64/extensions.rs"]
mod native;

#[path = "../../../../server/tests/basis/execution/extensions.rs"]
mod scheduled;

guest::entry! {
    platform: platform::Platform {
        vector: platform::Vector::V128,
        ..platform::Platform::native(1)
    },
    test: |boot| {
        native::check(&boot, Floating::Double, Some(16));
        scheduled::check(boot, Floating::Double, Some(16), guest::finish)
    },
}
