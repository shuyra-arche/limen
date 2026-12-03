use super::{Counter, Floor, ProcessorId, Register, Sample, duration, later_count};
use core::{
    num::NonZeroU64,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
    time::Duration,
};

static COUNT: AtomicU64 = AtomicU64::new(10);

struct Native<const KIND: u8>;

// A controlled real test backend for the production register admission.
unsafe impl<const KIND: u8> Register for Native<KIND> {
    type Description<'source> = Option<NonZeroU64>;
    type Failure = ();

    unsafe fn frequency(description: &Self::Description<'_>) -> Result<NonZeroU64, Self::Failure> {
        description.ok_or(())
    }

    unsafe fn read() -> u64 {
        match KIND {
            0 => COUNT.load(Relaxed),
            1 => 12,
            _ => panic!("unadmitted or foreign processor must not be sampled"),
        }
    }
}

#[test]
fn conversion_floors_subnanosecond_samples_and_preserves_long_intervals() {
    let hz = NonZeroU64::new(3).unwrap();
    assert_eq!(duration(2, hz, Floor), Duration::new(0, 666_666_666));
    assert_eq!(duration(4, hz, Floor), Duration::new(1, 333_333_333));
    assert_eq!(
        duration(u64::MAX, NonZeroU64::new(1).unwrap(), Floor),
        Duration::from_secs(u64::MAX)
    );
    let hz = NonZeroU64::new(u64::MAX).unwrap();
    assert_eq!(
        duration(u64::MAX - 1, hz, Floor),
        Duration::from_nanos(999_999_999)
    );
}

#[test]
fn deadline_conversion_rounds_up_and_refuses_empty_or_wrapping_targets() {
    let hz = NonZeroU64::new(3).unwrap();
    assert_eq!(later_count(50, hz, Duration::from_nanos(1)), Some(51));
    assert_eq!(
        later_count(50, hz, Duration::from_nanos(333_333_334)),
        Some(52)
    );
    assert_eq!(later_count(50, hz, Duration::ZERO), None);
    assert_eq!(later_count(u64::MAX, hz, Duration::from_secs(1)), None);
    assert_eq!(later_count(0, hz, Duration::from_secs(u64::MAX)), None);
}

#[test]
fn samples_and_deadlines_keep_their_exact_clock_domain() {
    let processor = ProcessorId::new(1);
    let hertz = NonZeroU64::new(1_000).unwrap();
    COUNT.store(10, Relaxed);
    let clock = unsafe { Counter::register::<Native<0>>(processor, &Some(hertz)) }.unwrap();
    let other = unsafe { Counter::register::<Native<1>>(processor, &Some(hertz)) }.unwrap();
    let foreign = unsafe { Counter::register::<Native<2>>(processor, &Some(hertz)) }.unwrap();
    assert!(unsafe { Counter::register::<Native<2>>(processor, &None) }.is_err());
    assert_eq!(clock.processor(), processor);
    assert_eq!(clock.frequency(), hertz);
    assert!(Sample::reported(&foreign, ProcessorId::new(2)).is_none());

    let earlier = Sample::reported(&clock, processor).unwrap();
    COUNT.store(12, Relaxed);
    let later = Sample::reported(&clock, processor).unwrap();
    let other_sample = Sample::reported(&other, processor).unwrap();
    assert_eq!(later.elapsed_since(earlier), Some(Duration::from_millis(2)));
    assert_eq!(earlier.elapsed_since(later), None);
    assert_eq!(later.elapsed_since(other_sample), None);
    COUNT.store(0, Relaxed);
    let wrapped = Sample::reported(&clock, processor).unwrap();
    assert_eq!(wrapped.elapsed_since(later), None);

    let deadline = earlier.after(Duration::from_millis(2)).unwrap();
    assert_eq!(deadline.count_for(&clock), Some(12));
    assert_eq!(deadline.count_for(&other), None);
}

/// Admit an actual controlled counter through the shared Clock and timing contract.
/// This fixture supplies no native execution or leave evidence.
pub(crate) fn controlled_timing(processor: ProcessorId) -> super::super::LocalTiming<'static> {
    use super::super::timing::{LocalTiming, TimingBounds};
    use std::boxed::Box;

    let hz = NonZeroU64::new(1_000).unwrap();
    let clock = Box::leak(Box::new(super::Clock {
        counter: unsafe { Counter::register::<Native<1>>(processor, &Some(hz)) }.unwrap(),
    }));
    let sample = Sample::reported(&clock.counter, processor).unwrap();
    unsafe {
        LocalTiming::admit_observed(
            clock,
            TimingBounds {
                minimum_hertz: hz,
                maximum_hertz: hz,
                count_error: 0,
                valid: 0..=10_000,
            },
            sample,
        )
    }
    .unwrap()
}
