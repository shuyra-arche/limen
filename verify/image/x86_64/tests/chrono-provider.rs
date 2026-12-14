#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use core::arch::x86_64::__cpuid;
use guest::platform;
use metal_x86_64::chrono::{
    Tsc as Native,
    counter::Tsc,
    description::{Failure, TscDescription},
};

#[path = "../../tests/chrono/provider.rs"]
mod provider;
use provider::{Observed, Snapshot, snapshot};

guest::entry! {
    platform: platform::Platform::native(1),
    test: |boot| {
        uefi_fixture::check_handoff(&boot, None);
        let basic = __cpuid(0).eax;
        let extended = __cpuid(0x8000_0000).eax;
        assert_ne!(__cpuid(1).edx & (1 << 4), 0);
        assert!(extended < 0x8000_0007 || __cpuid(0x8000_0007).edx & (1 << 8) == 0);
        assert!(basic < 0x15 || __cpuid(0x15).ecx == 0);
        let description = TscDescription::describe().unwrap();
        let untouched = [Snapshot::default(); 2];
        assert_eq!([snapshot(0), snapshot(1)], untouched);

        // The selected q35/TCG machine exposes a TSC, but does not enumerate
        // an invariant rate. Real serialized delegates cannot supply that
        // missing fact. Both must be rejected before their first read.
        assert!(matches!(
            unsafe { Tsc::admit::<Observed<Native, 0>>(description) },
            Err(Failure::VariableRate)
        ));
        assert_eq!([snapshot(0), snapshot(1)], untouched);
        assert!(matches!(
            unsafe { Tsc::admit::<Observed<Native, 1>>(description) },
            Err(Failure::VariableRate)
        ));
        assert_eq!([snapshot(0), snapshot(1)], untouched);
        metal::boot::treaty::write("PASS chrono-provider tsc-rejected=2 provider-reads=0 invariant=0\n");
    },
}
