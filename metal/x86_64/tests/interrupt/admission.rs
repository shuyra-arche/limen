#[test]
fn local_apic_admission_is_available_without_a_native_probe() {
    let _ = crate::interrupt::apic::LocalApic::admit;
}
