#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

#[path = "../../../server/tests/metal/sync/collected/mod.rs"]
mod contracts;
#[path = "../machine/sync.rs"]
mod machine;

guest::entry! {
    platform: machine::PLATFORM,
    test: collected,
}
