//! Uncontended synchronization on a one-Hart machine.
#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

#[path = "../metal/machine/local.rs"]
mod local;
#[path = "../metal/machine/mod.rs"]
mod machine;

#[path = "../metal/sync/local.rs"]
mod sync;

guest::entry! {
    platform: local::PLATFORM,
    bench: |boot| machine::observe::<{ local::PLATFORM.processors as usize }>(&boot, |clock, _| {
        sync::run(clock)
    }),
}
