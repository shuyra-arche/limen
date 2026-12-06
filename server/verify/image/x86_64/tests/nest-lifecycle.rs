#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;

#[path = "../../../../tests/entry/boot/uefi/nest.rs"]
mod native;

#[path = "../../../../benches/metal/machine/stack.rs"]
mod stack;

static mut WATERMARK: Option<stack::Watermark> = None;

fn measured_complete() -> ! {
    // The single original major transfers this measurement through its
    // existing completion callback after every native assertion has finished.
    let watermark = unsafe { (&mut *(&raw mut WATERMARK)).take().unwrap() };
    watermark.report("nest-lifecycle");
    guest::finish()
}

guest::entry! {
    platform: platform::Platform::native(4),
    prepare: native::prepare,
    // The Debug Recoverable scenario reached its native assertions
    // and then tripped the 96 KiB major-stack guard. Admit its own larger
    // stack. Recoverable publication joins eighteen actual Turn nodes,
    // including the new independent record Pool.
    major: (128 * 1024, 18),
    test: |boot| {
        if option_env!("LIMEN_MEMORY_MEASUREMENT").is_some() {
            unsafe { WATERMARK = Some(stack::Watermark::paint(boot.stack_range())); }
            native::check(boot, measured_complete)
        } else {
            native::check(boot, guest::finish)
        }
    },
}
