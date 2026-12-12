#[test]
fn gic_system_register_feature_ignores_adjacent_fields() {
    use metal::processor::description::aarch64::isa::{Aarch64Extension, Aarch64Isa};

    for field in 0..16 {
        let bits = !(0xf << 24) | (field << 24);
        assert_eq!(
            Aarch64Isa::describe(bits).has(Aarch64Extension::GicSystemRegisters),
            matches!(field, 1 | 3)
        );
    }
}
