#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;

const PLATFORM: platform::Platform = platform::Platform::native(4);

guest::entry! {
    platform: PLATFORM,
    prepare: || {
        #[cfg(all(feature = "bench", target_arch = "x86_64"))]
        uefi_fixture::q35::prepare_minor()?;
        Ok(())
    },

    test: {
        collected;
        #[path = "../../../tests/metal/sync/collected/mod.rs"]
        mod contracts;
    },

    bench: {
        |boot| machine::observe::<{ PLATFORM.processors as usize }>(&boot, |clock, processors| {
            measurement::check(&boot, clock, processors)
        });
        #[path = "../../../benches/metal/machine/mod.rs"]
        mod machine;
        #[path = "../../../benches/metal/sync/shared/mod.rs"]
        mod measurement;
    },
}
