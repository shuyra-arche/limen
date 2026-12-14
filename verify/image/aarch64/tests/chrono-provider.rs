#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;
use metal::{
    chrono::treaty::{Clock, Sample},
    description::treaty::devicetree::Error,
    processor::description::aarch64::cpu::Aarch64Cpus,
};
use metal_aarch64::chrono::{
    VirtualCounter as Native, counter::VirtualCounter, description::GenericCounter,
};

#[path = "../../tests/chrono/provider.rs"]
mod provider;
use provider::{Observed, Snapshot, snapshot};

guest::entry! {
    // The original DT must describe another PE for the rejected scope.
    platform: platform::Platform::native(2),
    test: |boot| {
        uefi_fixture::check_handoff(&boot, None);
        let tree = boot.device_tree_description().unwrap();
        let cpus = Aarch64Cpus::read(&tree).unwrap().unwrap();
        assert!(cpus.cpu(boot.processor() as u64).unwrap().enabled());
        let other = cpus.candidates()
            .find(|cpu| cpu.enabled() && cpu.id() != boot.processor() as u64)
            .expect("another original enabled PE");
        let other = usize::try_from(other.id()).unwrap();
        let description = GenericCounter::describe(&tree).unwrap().unwrap();
        let untouched = [Snapshot::default(); 2];
        assert_eq!([snapshot(0), snapshot(1)], untouched);

        // EL1 CNTVCT/CNTFRQ access and the actual virtual time domain are
        // retained here. A request for another PE must reject before probing.
        assert!(matches!(
            unsafe { VirtualCounter::admit::<Observed<Native, 0>>(description, other) },
            Err(Error::Conflict)
        ));
        assert_eq!([snapshot(0), snapshot(1)], untouched);

        let first = unsafe {
            VirtualCounter::admit::<Observed<Native, 0>>(description, boot.processor())
        }.unwrap();
        assert_eq!(snapshot(0).reads, 0);
        assert!(snapshot(0).frequency_reads > 0);
        assert_eq!(snapshot(1), untouched[1]);
        let initial = sample::<0>(first.clock());
        let before = snapshot(0);
        let second = unsafe {
            VirtualCounter::admit::<Observed<Native, 1>>(description, boot.processor())
        }.unwrap();
        assert_eq!(snapshot(0), before);
        assert_eq!(snapshot(1).reads, 0);
        assert!(snapshot(1).frequency_reads > 0);
        for (id, counter) in [(0, &first), (1, &second)] {
            assert_eq!(counter.source(), description.source());
            assert_eq!(counter.clock().processor(), boot.processor());
            assert_eq!(counter.clock().frequency().get(), snapshot(id).hertz);
            if let Some(hertz) = description.described_frequency() {
                assert_eq!(counter.clock().frequency().get(), u64::from(hertz.get()));
            }
        }

        // Each Clock keeps its own selected read and original frequency.
        let other = sample::<1>(second.clock());
        let later = sample::<0>(first.clock());
        assert!(later.elapsed_since(initial).is_some());
        assert_eq!(later.elapsed_since(other), None);
        assert_eq!(other.elapsed_since(initial), None);
        let deadline = first.clock().deadline(initial.count());
        assert_eq!(first.clock().count_for(deadline), Some(initial.count()));
        assert_eq!(second.clock().count_for(deadline), None);
        let deadline = second.clock().deadline(other.count());
        assert_eq!(second.clock().count_for(deadline), Some(other.count()));
        assert_eq!(first.clock().count_for(deadline), None);
        metal::boot::treaty::write("PASS chrono-provider virtual=1 frequency=1 providers=2 scope-rejected=1 isolated=1\n");
    },
}

fn sample<const ID: usize>(clock: &Clock) -> Sample<'_> {
    let mut expected = [snapshot(0), snapshot(1)];
    let sample = clock.sample().expect("original local counter");
    let actual = [snapshot(0), snapshot(1)];
    assert!(actual[ID].reads > expected[ID].reads);
    expected[ID].reads = actual[ID].reads;
    expected[ID].count = sample.count();
    assert_eq!(actual, expected);
    sample
}
