#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

#[path = "../machine/sync.rs"]
mod topology;
#[path = "../../../benches/metal/machine/mod.rs"]
mod machine;
#[path = "../../../benches/metal/sync/shared/mod.rs"]
mod measurement;

guest::entry! {
    platform: topology::PLATFORM,
    prepare: || {
        #[cfg(target_arch = "x86_64")]
        uefi_fixture::q35::prepare_minor()?;
        Ok(())
    },
    bench: |boot| machine::observe::<{ topology::PLATFORM.processors as usize }>(&boot, |clock, processors| {
        measurement::check(&boot, clock, processors)
    }),
}
