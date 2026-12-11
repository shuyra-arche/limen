#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use core::{hint::spin_loop, time::Duration};
use guest::platform;
use limen_server::metal::platform::boot::treaty::write;

#[path = "../../../../server/tests/metal/chrono/observation.rs"]
mod observation;

guest::entry! {
    platform: platform::Platform::native(4),
    test: |boot| {
        uefi_fixture::check_handoff(&boot, None);
        // This image retains the q35 fixture's exclusive HPET handoff.
        let hpet = unsafe { uefi_fixture::q35::hpet(&boot) };
        let clock = hpet.clock();
        assert_eq!(clock.processor(), boot.processor());
        assert_eq!(clock.frequency().get(), 100_000_000);
        observation::observe(clock);
        let initial = clock.sample().unwrap();
        let duration = Duration::from_millis(1);
        assert!(initial.after(duration).is_some());
        for _ in 0..200_000 {
            let now = clock.sample().expect("original mapped HPET");
            if now.elapsed_since(initial).unwrap() >= duration {
                write("PASS hpet original-acpi=1 native-counter=1 rate=1 elapsed=1\n");
                return;
            }
            spin_loop();
        }
        panic!("HPET did not advance");
    },
}
