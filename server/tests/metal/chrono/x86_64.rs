use super::{Failure, ProcessorId, TscDescription, frequency, kvm_frequency, kvm_timing_leaf};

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
        kvm_timing: None,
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

#[test]
fn virtual_rate_requires_the_actual_kvm_protocol_and_valid_units() {
    let signature = [
        u32::from_le_bytes(*b"KVMK"),
        u32::from_le_bytes(*b"VMKV"),
        u32::from_le_bytes(*b"M\0\0\0"),
    ];
    assert!(kvm_timing_leaf(true, 0x4000_0010, signature));
    assert!(!kvm_timing_leaf(false, 0x4000_0010, signature));
    assert!(!kvm_timing_leaf(true, 0x4000_0001, signature));
    assert!(!kvm_timing_leaf(true, 0x4000_0100, signature));
    assert!(!kvm_timing_leaf(true, 0x4000_0010, [0; 3]));
    assert_eq!(
        kvm_frequency([2_500_001, 1_000_000, 0, 0]).unwrap().get(),
        2_500_001_000
    );
    for invalid in [[0, 1, 0, 0], [1, 1, 1, 0], [1, 1, 0, 1]] {
        assert_eq!(kvm_frequency(invalid), None);
    }
}

#[test]
fn qualified_virtual_frequency_does_not_bypass_tsc_or_conflict_checks() {
    let original = TscDescription {
        processor: ProcessorId::new(7),
        present: true,
        invariant: true,
        ratio: None,
        kvm_timing: Some([2_000_000, 1_000_000, 0, 0]),
    };
    assert_eq!(original.frequency().unwrap().get(), 2_000_000_000);
    assert_eq!(
        TscDescription {
            ratio: Some([3, 250, 0]),
            ..original
        }
        .frequency(),
        original.frequency()
    );
    assert_eq!(
        TscDescription {
            invariant: false,
            ..original
        }
        .frequency(),
        Err(Failure::VariableRate)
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
            ratio: Some([3, 250, 24_000_000]),
            ..original
        }
        .frequency(),
        original.frequency()
    );
    for ratio in [Some([3, 1, 10]), Some([3, 250, 25_000_000])] {
        assert_eq!(
            TscDescription { ratio, ..original }.frequency(),
            Err(Failure::Frequency)
        );
    }
    for kvm_timing in [Some([0; 4]), Some([2_000_000, 0, 1, 0])] {
        assert_eq!(
            TscDescription {
                kvm_timing,
                ..original
            }
            .frequency(),
            Err(Failure::Frequency)
        );
    }
}
