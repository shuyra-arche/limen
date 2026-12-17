#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;
use limen_server::entry::boot::observer::StopAt;

const STOP_AT: StopAt = StopAt::PairedDelivery;

const CLOSE_BEFORE_ENTER: bool = false;
const PRIVATE_STACK_HANDOFF: bool = false;
const PROCESSORS: usize = 1;
const DISPATCHER_HANDOFF: bool = true;

#[path = "../../../../server/tests/entry/boot/sbi/kernel_nest/mod.rs"]
mod handoff;

guest::entry! {
    platform: platform::Platform::native(PROCESSORS as u8),
    major: (metal::processor::treaty::stack::BOOT, 30),
    server: handoff::Machine,
}
