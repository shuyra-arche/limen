#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;

#[path = "../../../tests/basis/execution/lifecycle/mod.rs"]
mod native;

#[cfg(target_os = "uefi")]
fn prepare() -> Result<(), uefi::Status> {
    #[cfg(target_arch = "x86_64")]
    uefi_fixture::q35::calibrate()?;
    native::prepare_uefi()
}

guest::entry! {
    platform: platform::Platform::native(4),
    prepare: prepare,
    // Copy publishes the queue, payload, spending roles, Cell, Flat and
    // retirement owners under one Turn alongside the original producer.
    // A hosted Copy grant adds its original Cage Origin to the joint Turn.
    major: (32 * 1024, 11),
    test: |boot| {
        native::check(boot, guest::finish)
    },
}
