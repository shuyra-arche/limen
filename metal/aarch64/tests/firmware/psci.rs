use super::*;

#[test]
fn version_and_feature_failures_preserve_the_firmware_result() {
    let required = PsciVersion { major: 1, minor: 0 };
    for (raw, error) in [
        (0xffff_fffeusize as isize, PsciError::Firmware(-2)),
        (2, PsciError::Version),
    ] {
        assert_eq!(
            verify(required, |op, arg| {
                assert_eq!((op, arg), (0x8400_0000, 0));
                raw
            }),
            Err(error)
        );
    }
    for absent in [0xc400_0003, 0xc400_0004, 0x8400_0008] {
        assert_eq!(
            verify(required, |op, arg| match op {
                0x8400_0000 => 0x10000,
                0x8400_000a if arg == absent => -1,
                0x8400_000a => 0,
                _ => panic!("unexpected PSCI operation"),
            }),
            Err(PsciError::Firmware(-1))
        );
    }
}

#[test]
fn legacy_endpoint_does_not_require_the_features_call() {
    let legacy = PsciVersion { major: 0, minor: 2 };
    assert_eq!(
        verify(legacy, |op, _| {
            assert_eq!(op, 0x8400_0000);
            2
        }),
        Ok(legacy)
    );
}
