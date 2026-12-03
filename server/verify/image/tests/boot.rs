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

guest::entry! {
    // The basic major contract does not require a synthetic minor.
    platform: platform::Platform::native(1),
    test: |mut boot| {
        #[cfg(target_os = "uefi")]
        uefi_fixture::check_handoff(&boot, None);
        assert_ne!(boot.processor(), usize::MAX);
        assert!(!boot.stack_range().is_empty());
        let _major = boot.take_major().expect("original major ownership");
        assert!(boot.take_major().is_none());
        assert_eq!(turn_capacity(), Some(5));
        if option_env!("LIMEN_MEMORY_MEASUREMENT").is_some() {
            zero_native::check();
            layout::report();
        }
    },
}
