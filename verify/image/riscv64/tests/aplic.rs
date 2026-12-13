#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;

use limen_server::utils::sync::treaty::turn_capacity;

#[path = "../../../../server/tests/metal/interrupt/riscv64/external/native_aplic.rs"]
mod scenario;

guest::entry! {
    platform: platform::Platform::riscv64_virt(1, metal_platform::qemu::riscv64::virt_aplic::INTERRUPTS),
    test: |boot| {
        assert_eq!(boot.processor(), 0);
        assert!(boot.riscv_cpus().cpu(1).is_none());
        assert_eq!(turn_capacity(), Some(5));
        scenario::check(boot);
    },
}
