//! Compile the actual controller admission boundary without native authority.

use limen_server::metal::interrupt::{riscv64::external::aplic, x86_64::internal::apic};

#[test]
fn controller_admission_exists_in_the_ordinary_library() {
    // Resolve the real production operations, not a test-only copy or stub.
    // No native probe, mapping, or exclusive reception is fabricated or used.
    let _ = (apic::LocalApic::admit, aplic::Domain::admit);
}

#[test]
fn gic_system_register_feature_ignores_adjacent_fields() {
    use limen_server::metal::processor::description::aarch64::isa::{Aarch64Extension, Aarch64Isa};

    for field in 0..16 {
        let bits = !(0xf << 24) | (field << 24);
        assert_eq!(
            Aarch64Isa::describe(bits).has(Aarch64Extension::GicSystemRegisters),
            matches!(field, 1 | 3)
        );
    }
}
