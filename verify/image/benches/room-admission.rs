//! Local Room admission measurement with independent prepaid material.
#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

#[path = "../../../server/benches/basis/room/admission.rs"]
mod admission;
#[path = "../../../server/benches/metal/machine/local.rs"]
mod local;
#[path = "../../../server/benches/metal/machine/mod.rs"]
mod machine;

guest::entry! {
    platform: local::PLATFORM,
    bench: |mut boot| {
        let workload = admission::Workload::prepare(&mut boot);
        machine::observe::<{ local::PLATFORM.processors as usize }>(&boot, |clock, _| {
            workload.measure(clock)
        })
    },
}
