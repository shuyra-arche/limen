#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

#[path = "../../../server/benches/metal/machine/mod.rs"]
mod machine;
#[path = "../../../server/benches/utils/sync/shared/mod.rs"]
mod measurement;
#[path = "../machine/sync.rs"]
mod topology;

use topology::PLATFORM;

guest::entry! {
    platform: PLATFORM,
    prepare: || {
        #[cfg(target_arch = "x86_64")]
        uefi_fixture::q35::prepare_minor()?;
        Ok(())
    },
    bench: |boot| machine::observe::<{ PLATFORM.processors as usize }>(&boot, |clock, processors| {
        measurement::check(&boot, clock, processors)
    }),
}
