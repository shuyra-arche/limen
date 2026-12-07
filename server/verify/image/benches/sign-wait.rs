//! Native paired Sign cost probe.
#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

#[path = "../../../benches/basis/sign/clock.rs"]
mod clock;
#[path = "../../../benches/metal/machine/local.rs"]
mod local;
#[path = "../../../benches/metal/machine/stack.rs"]
mod stack;
#[path = "../../../benches/basis/sign/wait.rs"]
mod wait;

guest::entry! {
    platform: local::PLATFORM,
    major: (32 * 1024, 36),
    bench: |boot| { wait::prepare(boot) },
}
