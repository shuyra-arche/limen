use super::*;

#[test]
fn base_save_shape_requires_real_capabilities_and_strict_access_fields() {
    for fp in 0..4 {
        for sve in 0..4 {
            for sme in 0..4 {
                let bits = (fp << 20) | (sve << 16) | (sme << 24) | (1 << 28);
                let access = FloatingControl::from_bits(bits);
                for features in [0, 0x11, 0xff, 0x01, 0x22] {
                    assert_eq!(
                        base_simd(Aarch64Isa::from_pfr0(features << 16), access),
                        matches!(features, 0 | 0x11)
                            && matches!(fp, 1 | 3)
                            && sve == 0
                            && sme == 0
                    );
                }
            }
        }
    }
}
