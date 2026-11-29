//! Uncontended synchronization on a one-Hart machine.
#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

#[path = "../metal/machine.rs"]
mod machine;

#[path = "../metal/sync/local.rs"]
mod sync;

guest::entry! {
    platform: machine::LOCAL,
    bench: sync::check,
}
