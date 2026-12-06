#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;

use limen_server::metal::sync::treaty::turn_capacity;

#[path = "../../../benches/cross/mapping/layout.rs"]
mod layout;
#[path = "../../../tests/basis/nest/zero_native.rs"]
mod zero_native;

// The zero-native measurement also publishes a real Cage Origin, one typed
// record and an independent holding. Creating a Context also joins its
// typed record directory, holding and close receiver (eight Turns).
const NODES: usize = if option_env!("LIMEN_MEMORY_MEASUREMENT").is_some() {
    8
} else {
    5
};

guest::entry! {
    // The basic major contract does not require a synthetic minor.
    platform: platform::Platform::native(1),
    prepare: zero_native::prepare,
    major: (32 * 1024, NODES),
    test: |mut boot| {
        #[cfg(target_os = "uefi")]
        uefi_fixture::check_handoff(&boot, None);
        assert_ne!(boot.processor(), usize::MAX);
        assert!(!boot.stack_range().is_empty());
        let _major = boot.take_major().expect("original major ownership");
        assert!(boot.take_major().is_none());
        assert_eq!(turn_capacity(), Some(NODES));
        if option_env!("LIMEN_MEMORY_MEASUREMENT").is_some() {
            zero_native::check(&boot);
        }
        // Layout is a target observation, not a timing workload. Keep it
        // in the ordinary guest archive, with the normal five-node contract.
        layout::report();
    },
}
