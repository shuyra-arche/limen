//! A measurement transport smoke benchmark over the admitted local timebase.
#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

#[path = "../../../server/benches/metal/machine/local.rs"]
mod local;
#[path = "../../../server/benches/metal/machine/mod.rs"]
mod machine;

#[path = "../../../server/benches/metal/chrono/clock.rs"]
mod clock;

guest::entry! {
    platform: local::PLATFORM,
    bench: |boot| machine::observe::<{ local::PLATFORM.processors as usize }>(&boot, |clock, _| {
        clock::measure(clock)
    }),
}
