use super::*;

#[test]
fn base_save_shape_requires_real_capabilities_and_strict_access_fields() {
    for fp in 0..4 {
        for sve in 0..4 {
            for sme in 0..4 {
                let bits = (fp << 20) | (sve << 16) | (sme << 24) | (1 << 28);
                let access = Cpacr::from_bits(bits);
                for features in 0..256 {
                    assert_eq!(
                        base_simd(Aarch64Isa::describe(features << 16), access),
                        matches!(features, 0 | 0x11) && matches!(fp, 1 | 3) && sve == 0 && sme == 0
                    );
                }
            }
        }
    }
}

#[test]
fn scalable_save_shape_requires_sve_and_excludes_sme() {
    let isa = Aarch64Isa::describe(1 << 32);
    let access = Cpacr::from_bits((3 << 20) | (3 << 16));
    assert!(sve_128_allowed(isa, access, 0));
    assert!(!sve_128_allowed(Aarch64Isa::describe(0), access, 0));
    assert!(!sve_128_allowed(isa, access, 1 << 24));
    assert!(!sve_128_allowed(
        isa,
        Cpacr::from_bits(access.bits() | (1 << 24)),
        0,
    ));
    let combined = Cpacr::from_bits(access.bits() | (3 << 24));
    assert!(sme_128_allowed(isa, combined, 1 << 24));
    assert!(sme_128_allowed(isa, combined, 2 << 24));
    assert!(!sme_128_allowed(isa, combined, 0));
    assert!(!sme_128_allowed(isa, access, 2 << 24));
}
