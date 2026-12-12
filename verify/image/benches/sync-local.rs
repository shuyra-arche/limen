//! Uncontended synchronization on a one-Hart machine.
#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

#[path = "../../../server/benches/metal/machine/local.rs"]
mod local;
#[path = "../../../server/benches/metal/machine/mod.rs"]
mod machine;

#[path = "../../../server/benches/utils/sync/local.rs"]
mod sync;

guest::entry! {
    platform: local::PLATFORM,
    bench: |boot| machine::observe::<{ local::PLATFORM.processors as usize }>(&boot, |clock, _| {
        sync::run(clock)
    }),
}
