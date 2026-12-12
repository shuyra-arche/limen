//! Exercise the original production metering transition with controlled observations.

use core::{
    num::NonZeroU64,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
    time::Duration,
};

use super::{
    super::{
        meter::PreparedMeter,
        timing::{DurationBounds, LocalTiming, TimingBounds},
    },
    Clock, Counter, ProcessorId, Register, Sample,
};

static COUNT: AtomicU64 = AtomicU64::new(1_000);

struct Native;

unsafe impl Register for Native {
    type Description<'source> = NonZeroU64;
    type Failure = ();

    unsafe fn frequency(description: &Self::Description<'_>) -> Result<NonZeroU64, Self::Failure> {
        Ok(*description)
    }

    unsafe fn read() -> u64 {
        COUNT.load(Relaxed)
    }
}

fn admitted_clock() -> Clock {
    Clock {
        counter: unsafe {
            Counter::register::<Native>(ProcessorId::new(1), &NonZeroU64::new(1_500).unwrap())
        }
        .unwrap(),
    }
}

fn sample(clock: &Clock, count: u64) -> Sample<'_> {
    COUNT.store(count, Relaxed);
    Sample::reported(&clock.counter, ProcessorId::new(1)).unwrap()
}

fn bounds(count_error: u64) -> TimingBounds {
    TimingBounds {
        minimum_hertz: NonZeroU64::new(1_000).unwrap(),
        maximum_hertz: NonZeroU64::new(2_000).unwrap(),
        count_error,
        valid: 0..=10_000,
    }
}

#[test]
fn preparation_retains_original_timing_and_distinguishes_all_receipts() {
    let clock = admitted_clock();
    let other = admitted_clock();
    let opening = sample(&clock, 1_000);
    let timing = unsafe { LocalTiming::admit_observed(&clock, bounds(1), opening) }.unwrap();
    let different = unsafe { LocalTiming::admit_observed(&clock, bounds(10), opening) }.unwrap();
    let foreign = sample(&other, 1_000);
    assert!(unsafe { LocalTiming::admit_observed(&clock, bounds(1), foreign) }.is_none());

    let prepared = PreparedMeter::new(&timing, 7);
    let prepared = prepared.start(foreign).err().unwrap();
    let prepared = prepared.start(sample(&clock, 9_999)).err().unwrap();
    assert_eq!(prepared.occupancy(), 7);
    let meter = prepared.start(opening).ok().unwrap();
    assert_eq!(meter.occupancy(), 7);
    let end = sample(&clock, 1_009);
    let measured = meter.close(Some(end));
    assert!(!measured.is_unused());
    assert_eq!(measured.occupancy(), 7);
    let expected = Some(DurationBounds {
        minimum: Duration::from_micros(2_500),
        maximum: Duration::from_millis(13),
    });
    assert_eq!(measured.evidence(), expected);
    assert_eq!(measured.evidence(), expected);
    assert_ne!(different.measure(opening, end), expected);

    for end in [
        None,
        Some(foreign),
        Some(sample(&clock, 999)),
        Some(sample(&clock, 9_999)),
    ] {
        let meter = PreparedMeter::new(&timing, 8).start(opening).ok().unwrap();
        let uncertain = meter.close(end);
        assert_eq!(uncertain.occupancy(), 8);
        assert!(!uncertain.is_unused());
        assert_eq!(uncertain.evidence(), None);
    }

    let unused = PreparedMeter::new(&timing, 9).unused();
    assert!(unused.is_unused());
    assert_eq!(unused.occupancy(), 9);
    assert_eq!(
        unused.evidence(),
        Some(DurationBounds {
            minimum: Duration::ZERO,
            maximum: Duration::ZERO,
        })
    );
}
