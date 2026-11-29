//! Portable field interpretation through the ordinary production library.

use kernel::metal::processor::description::{
    aarch64::status as arm,
    riscv64::status::{Extension, Status},
    x86_64::status,
};

#[test]
fn native_fields_have_portable_value_contracts() {
    let status = Status::from_bits(1 << 13);
    assert!(status.masked());
    assert_eq!(status.floating(), Extension::Initial);
    assert_eq!(status.vector(), Extension::Off);
    assert!(status.additional_off());
    assert!(!status.extensions_off());
    assert!(Status::from_bits(0).extensions_off());
    assert!(arm::el1(4));
    assert!(!arm::el1(8));
    assert!(arm::masked_stack(0x3c0, 1));
    assert!(!arm::masked_stack(0x3c0, 0));
}

#[test]
fn x86_machine_status_preserves_privilege_masks_and_paging() {
    for privilege in 0..4 {
        assert_eq!(status::kernel_selector(0x28 | privilege), privilege == 0);
    }
    assert!(status::paging(1 << 31));
    assert!(!status::paging(1));
    assert!(status::interrupts_masked(2));
    assert!(!status::interrupts_masked(0x202));
}

#[test]
fn arm_capability_fields_are_distinct_from_access_controls() {
    use kernel::metal::processor::description::aarch64::{
        isa::{Aarch64Isa, Floating},
        status::FloatingControl,
    };

    for fp in 0..16 {
        for simd in 0..16 {
            let isa = Aarch64Isa::from_pfr0((fp << 16) | (simd << 20) | (0xf << 24));
            let expected = match (fp, simd) {
                (0, 0) => Some(Floating::Base),
                (1, 1) => Some(Floating::Half),
                (15, 15) => Some(Floating::Absent),
                _ => None,
            };
            assert_eq!(isa.floating(), expected);
        }
    }
    for fp in 0..4 {
        for sve in 0..4 {
            for sme in 0..4 {
                let access = FloatingControl::from_bits((fp << 20) | (sve << 16) | (sme << 24));
                assert_eq!(
                    (access.floating(), access.scalable(), access.streaming()),
                    (fp, sve, sme)
                );
            }
        }
    }
    for mask in 0..16 {
        assert_eq!(arm::irq_fiq_masked(mask << 6), mask & 3 == 3);
    }
}

#[test]
fn x86_identity_features_and_state_controls_are_distinct_facts() {
    use kernel::metal::processor::description::x86_64::{
        cpu::initial_apic_id,
        isa::{X86Extension, X86Isa},
        status::FloatingControl,
    };

    for id in [0, 7, 255] {
        assert_eq!(initial_apic_id((id << 24) | 0x00ff_ffff), id as u8);
    }
    let extensions = [
        X86Extension::Fxsave,
        X86Extension::Sse,
        X86Extension::Sse2,
        X86Extension::Xsave,
    ];
    for bits in 0..16 {
        let isa = X86Isa::from_leaf_one((bits & 8) << 23, (bits & 7) << 24);
        for (index, extension) in extensions.into_iter().enumerate() {
            assert_eq!(isa.has(extension), bits & (1 << index) != 0);
        }
    }
    for bits in 0..32 {
        let status = FloatingControl::from_registers(
            (bits & 3) << 2,
            ((bits & 4) << 7) | ((bits & 8) << 15),
            ((bits & 16) << 23) as u32,
        );
        assert_eq!(status.emulation(), bits & 1 != 0);
        assert_eq!(status.switched(), bits & 2 != 0);
        assert_eq!(status.os_fxsave(), bits & 4 != 0);
        assert_eq!(status.os_xsave(), bits & 8 != 0);
        assert_eq!(status.reported_xsave(), bits & 16 != 0);
    }
    let isa = X86Isa::from_leaf_one(1 << 27, 0);
    assert!(!isa.has(X86Extension::Xsave));
}
