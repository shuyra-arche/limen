#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;
use metal::chrono::treaty::{Clock, Sample};
use metal_riscv64::chrono::{Time, counter::Counter, description::RiscvTimebase};

#[path = "../../tests/chrono/provider.rs"]
mod provider;
use provider::{Observed, Snapshot, snapshot};

guest::entry! {
    // The other real hart supplies a rejected scope, not another executor.
    platform: platform::Platform::native(2),
    test: |boot| {
        let hart = boot.processor() as u64;
        let cpus = boot.riscv_cpus();
        assert!(cpus.cpu(hart).unwrap().enabled());
        let other = cpus.candidates()
            .find(|cpu| cpu.enabled() && cpu.id() != hart)
            .expect("another original enabled hart");
        let tree = boot.device_tree_description().unwrap();
        let timebase = RiscvTimebase::describe(&tree).unwrap().unwrap();
        assert_eq!(timebase.source(), cpus.source());
        let untouched = [Snapshot::default(); 2];
        assert_eq!([snapshot(0), snapshot(1)], untouched);

        // Native time access and its original DT timebase remain valid on
        // the executing hart. Admission must check the requested scope.
        assert!(unsafe { Counter::admit::<Observed<Time, 0>>(timebase, other.id()) }.is_none());
        assert_eq!([snapshot(0), snapshot(1)], untouched);

        let first = unsafe { Counter::admit::<Observed<Time, 0>>(timebase, hart) }.unwrap();
        assert_eq!([snapshot(0), snapshot(1)], untouched);
        let initial = sample::<0>(first.clock());
        let before = [snapshot(0), snapshot(1)];
        let second = unsafe { Counter::admit::<Observed<Time, 1>>(timebase, hart) }.unwrap();
        assert_eq!([snapshot(0), snapshot(1)], before);
        for counter in [&first, &second] {
            assert_eq!(counter.source(), timebase.source());
            assert_eq!(counter.clock().processor(), boot.processor());
            assert_eq!(counter.clock().frequency().get(), u64::from(timebase.hertz()));
        }

        // Both non-generic Clocks stay live. Admitting the second provider
        // must not replace the first Clock's selected native read.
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
        metal::boot::treaty::write("PASS chrono-provider time=1 providers=2 scope-rejected=1 isolated=1\n");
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
