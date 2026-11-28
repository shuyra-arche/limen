use super::{Failure, ProcessorId, TscDescription, frequency};

#[test]
fn tsc_rate_requires_the_complete_exact_crystal_ratio() {
    assert_eq!(frequency(3, 250, 24_000_000).unwrap().get(), 2_000_000_000);
    assert_eq!(frequency(2, 350, 25_000_000).unwrap().get(), 4_375_000_000);
    assert_eq!(
        frequency(1, u32::MAX, u32::MAX).unwrap().get(),
        u64::from(u32::MAX).pow(2)
    );
    assert_eq!(frequency(0, 1, 1), None);
    assert_eq!(frequency(1, 0, 1), None);
    assert_eq!(frequency(1, 1, 0), None);
    assert_eq!(frequency(3, 1, 10), None);
}

#[test]
fn tsc_description_keeps_capability_failures_and_source_identity_distinct() {
    let original = TscDescription {
        processor: ProcessorId::new(7),
        present: true,
        invariant: true,
        ratio: Some([3, 250, 24_000_000]),
    };
    assert_eq!(original.processor.get(), 7);
    assert_eq!(original.frequency().unwrap().get(), 2_000_000_000);
    assert_ne!(
        original,
        TscDescription {
            processor: ProcessorId::new(8),
            ..original
        }
    );
    assert_eq!(
        TscDescription {
            present: false,
            ..original
        }
        .frequency(),
        Err(Failure::Absent)
    );
    assert_eq!(
        TscDescription {
            invariant: false,
            ..original
        }
        .frequency(),
        Err(Failure::VariableRate)
    );
    for ratio in [None, Some([0, 1, 1]), Some([3, 1, 10])] {
        assert_eq!(
            TscDescription { ratio, ..original }.frequency(),
            Err(Failure::Frequency)
        );
    }
}
