#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;

#[path = "../../../server/tests/basis/unit/inspection.rs"]
mod inspection;

#[cfg(target_os = "uefi")]
fn prepare() -> Result<(), uefi::Status> {
    inspection::prepare_uefi()
}

guest::entry! {
    platform: platform::Platform::native(1),
    prepare: prepare,
    // Unit, original Origin, two ancestor Nodes, Edge, source and receiver, record pool.
    major: (32 * 1024, 8),
    test: |boot| { inspection::check(boot); },
}
