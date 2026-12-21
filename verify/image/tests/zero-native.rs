#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;
use limen_server::utils::sync::treaty::turn_capacity;

#[path = "../../../server/benches/metal/machine/stack.rs"]
mod stack;
#[path = "../../../server/tests/basis/mapping/zero_native.rs"]
mod zero_native;

// The actual Nest publication, its Root, and the Context's independent
// holding, record supply and close receiver join the same eight-node budget.
const NODES: usize = 8;

guest::entry! {
    platform: platform::Platform::native(1),
    prepare: zero_native::prepare,
    major: (32 * 1024, NODES),
    test: |mut boot| {
        #[cfg(target_os = "uefi")]
        uefi_fixture::check_handoff(&boot, None);
        let _major = boot.take_major().expect("original major ownership");
        assert!(boot.take_major().is_none());
        assert_eq!(turn_capacity(), Some(NODES));
        // This one-processor guest exclusively owns its original major stack.
        let watermark = unsafe { stack::Watermark::paint(boot.stack_range()) };
        zero_native::check(&boot);
        watermark.report("zero-native");
    },
}
