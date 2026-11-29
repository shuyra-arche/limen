//! Portable field interpretation through the ordinary production library.

use limen_server::metal::processor::description::{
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
    assert_eq!(status.additional(), Extension::Off);
    assert!(!status.extensions_off());
    assert!(Status::from_bits(0).extensions_off());
    assert!(arm::CurrentEl::from_bits(4).el1());
    assert!(!arm::CurrentEl::from_bits(8).el1());
    assert!(arm::Daif::from_bits(0x3c0).all_masked());
    assert!(arm::StackSelect::from_bits(1).uses_sp_el1());
    assert!(!arm::StackSelect::from_bits(0).uses_sp_el1());
}

#[test]
fn x86_machine_status_preserves_privilege_masks_and_paging() {
    for privilege in 0..4 {
        let selector = status::CodeSelector::from_bits(0x28 | privilege);
        assert_eq!(selector.bits(), 0x28 | privilege);
        assert_eq!(selector.ring_zero(), privilege == 0);
    }
    assert!(status::Cr0::from_bits(1 << 31).paging());
    assert!(!status::Cr0::from_bits(1).paging());
    for fields in 0..16 {
        let raw = 2
            | ((fields & 1) << 9)
            | ((fields & 2) << 13)
            | ((fields & 4) << 15)
            | ((fields & 8) << 5);
        let flags = status::Flags::from_bits(raw);
        assert_eq!(flags.bits(), raw);
        assert_eq!(flags.interrupts_masked(), fields & 1 == 0);
        assert_eq!(flags.nested_task(), fields & 2 != 0);
        assert_eq!(flags.virtual_8086(), fields & 4 != 0);
        assert_eq!(flags.trap_enabled(), fields & 8 != 0);
    }
}

#[test]
fn arm_capability_fields_are_distinct_from_access_controls() {
    use limen_server::metal::processor::description::aarch64::{
        isa::{Aarch64Extension, Aarch64Isa},
        status::Cpacr,
    };

    for fp in 0..16 {
        for simd in 0..16 {
            let raw = (fp << 16) | (simd << 20) | (0xf << 24);
            let isa = Aarch64Isa::describe(raw);
            let decode = |value, half| match value {
                0 => Some(!half),
                1 => Some(true),
                15 => Some(false),
                _ => None,
            };
            assert_eq!(isa.source(), raw);
            assert_eq!(isa.supports(Aarch64Extension::Float), decode(fp, false));
            assert_eq!(
                isa.supports(Aarch64Extension::HalfPrecision),
                decode(fp, true)
            );
            assert_eq!(isa.supports(Aarch64Extension::AdvSimd), decode(simd, false));
            assert_eq!(
                isa.supports(Aarch64Extension::SimdHalfPrecision),
                decode(simd, true)
            );
            assert_eq!(isa.has(Aarch64Extension::Float), matches!(fp, 0 | 1));
            assert_eq!(isa.has(Aarch64Extension::HalfPrecision), fp == 1);
            assert_eq!(isa.has(Aarch64Extension::AdvSimd), matches!(simd, 0 | 1));
            assert_eq!(isa.has(Aarch64Extension::SimdHalfPrecision), simd == 1);
        }
    }
    for field in 0..16 {
        let isa = Aarch64Isa::describe((field << 24) | (field << 32));
        assert_eq!(
            isa.supports(Aarch64Extension::GicSystemRegisters),
            match field {
                0 => Some(false),
                1 | 3 => Some(true),
                _ => None,
            }
        );
        assert_eq!(
            isa.has(Aarch64Extension::GicSystemRegisters),
            matches!(field, 1 | 3)
        );
        assert_eq!(
            isa.supports(Aarch64Extension::ScalableVector),
            match field {
                0 => Some(false),
                1 => Some(true),
                _ => None,
            }
        );
        assert_eq!(isa.has(Aarch64Extension::ScalableVector), field == 1);
    }
    for fp in 0..4 {
        for sve in 0..4 {
            for sme in 0..4 {
                let bits = (fp << 20) | (sve << 16) | (sme << 24);
                let access = Cpacr::from_bits(bits);
                assert_eq!(access.bits(), bits);
                assert_eq!(
                    (
                        access.floating().bits(),
                        access.scalable().bits(),
                        access.streaming().bits()
                    ),
                    (fp, sve, sme)
                );
                for (field, raw) in [
                    (access.floating(), fp),
                    (access.scalable(), sve),
                    (access.streaming(), sme),
                ] {
                    assert_eq!(field.permits_el1(), matches!(raw, 1 | 3));
                }
            }
        }
    }
    for mask in 0..16 {
        assert_eq!(
            arm::Daif::from_bits(mask << 6).irq_fiq_masked(),
            mask & 3 == 3
        );
    }
}

#[test]
fn x86_identity_features_and_state_controls_are_distinct_facts() {
    use limen_server::metal::processor::description::x86_64::{
        cpu::initial_apic_id,
        isa::{Cpuid, X86Extension, X86Isa},
        status::{Cr0, Cr4, XsaveReport},
    };

    for id in [0, 7, 255] {
        assert_eq!(initial_apic_id((id << 24) | 0x00ff_ffff), id as u8);
    }
    let extensions = [
        (X86Extension::X87, 1, 0),
        (X86Extension::Tsc, 1, 4),
        (X86Extension::Msr, 1, 5),
        (X86Extension::Apic, 1, 9),
        (X86Extension::Pat, 1, 16),
        (X86Extension::Fxsave, 1, 24),
        (X86Extension::Sse, 1, 25),
        (X86Extension::Sse2, 1, 26),
        (X86Extension::X2Apic, 0, 21),
        (X86Extension::TscDeadline, 0, 24),
        (X86Extension::Xsave, 0, 26),
        (X86Extension::Avx, 0, 28),
    ];
    for (_, word, bit) in extensions {
        let mut raw = [0; 2];
        raw[word] = 1 << bit;
        let isa = X86Isa::describe(Cpuid::LeafOne(raw));
        assert_eq!(isa.source(), Cpuid::LeafOne(raw));
        assert_eq!(isa.supports(X86Extension::GigabytePages), None);
        assert_eq!(isa.supports(X86Extension::InvariantTsc), None);
        assert_eq!(isa.supports(X86Extension::SupervisorState), None);
        for (extension, expected_word, expected_bit) in extensions {
            let expected = word == expected_word && bit == expected_bit;
            assert_eq!(isa.supports(extension), Some(expected));
            assert_eq!(isa.has(extension), expected);
        }
    }
    for bit in 0..32 {
        let raw = 1u32 << bit;
        let extended = X86Isa::describe(Cpuid::Extended(raw));
        let power = X86Isa::describe(Cpuid::Power(raw));
        let xsave = X86Isa::describe(Cpuid::Xsave(raw));
        assert_eq!(extended.source(), Cpuid::Extended(raw));
        assert_eq!(power.source(), Cpuid::Power(raw));
        assert_eq!(xsave.source(), Cpuid::Xsave(raw));
        assert_eq!(
            extended.supports(X86Extension::GigabytePages),
            Some(bit == 26)
        );
        assert_eq!(power.supports(X86Extension::InvariantTsc), Some(bit == 8));
        assert_eq!(
            xsave.supports(X86Extension::SupervisorState),
            Some(bit == 3)
        );
        assert_eq!(extended.supports(X86Extension::InvariantTsc), None);
        assert_eq!(power.supports(X86Extension::SupervisorState), None);
        assert_eq!(xsave.supports(X86Extension::GigabytePages), None);
        for isa in [extended, power, xsave] {
            for (extension, _, _) in extensions {
                assert_eq!(isa.supports(extension), None);
                assert!(!isa.has(extension));
            }
            assert_eq!(isa.hypervisor(), None);
        }
        assert_eq!(
            X86Isa::describe(Cpuid::LeafOne([raw, 0])).hypervisor(),
            Some(bit == 31)
        );
    }
    for bits in 0..64 {
        let raw0 = (bits & 3) << 2;
        let raw4 = ((bits & 4) << 7) | ((bits & 8) << 15) | ((bits & 32) << 18);
        let ecx = ((bits & 16) << 23) as u32;
        let cr0 = Cr0::from_bits(raw0);
        let cr4 = Cr4::from_bits(raw4);
        let report = XsaveReport::from_ecx(ecx);
        assert_eq!(cr0.bits(), raw0);
        assert_eq!(cr4.bits(), raw4);
        assert_eq!(report.bits(), ecx);
        assert_eq!(cr0.emulation(), bits & 1 != 0);
        assert_eq!(cr0.switched(), bits & 2 != 0);
        assert_eq!(cr4.os_fxsave(), bits & 4 != 0);
        assert_eq!(cr4.os_xsave(), bits & 8 != 0);
        assert_eq!(report.enabled(), bits & 16 != 0);
        assert_eq!(cr4.cet_enabled(), bits & 32 != 0);
    }
    let isa = X86Isa::describe(Cpuid::LeafOne([1 << 27, 0]));
    assert!(!isa.has(X86Extension::Xsave));
}

#[test]
fn x86_legacy_identity_never_truncates_an_observed_extended_id() {
    use limen_server::metal::processor::description::x86_64::cpu::{
        Error, ExtendedIdentity, IdentitySource, TopologyLeaf, legacy_apic_id,
    };

    for leaf in [
        TopologyLeaf::Extended,
        TopologyLeaf::VersionTwo,
        TopologyLeaf::Amd,
    ] {
        for id in [0, 7, 255, 256, 263, u32::MAX] {
            let source = IdentitySource::Topology {
                leaf,
                registers: [4, 8, 1 << 8, id],
            };
            let described = ExtendedIdentity::describe(source).unwrap().unwrap();
            assert_eq!(described.source(), source);
            assert_eq!(described.id(), id);
            assert_eq!(
                legacy_apic_id(id << 24, Some(described)),
                u8::try_from(id).ok()
            );
            assert_eq!(
                legacy_apic_id(((id as u8).wrapping_add(1) as u32) << 24, Some(described)),
                None
            );
        }
        for (registers, expected) in [
            ([0, 0, 0, 0], Ok(None)),
            ([0, 1, 0, 7], Err(Error::MalformedTopology)),
            ([0, 0, 1 << 8, 7], Err(Error::MalformedTopology)),
            ([0, 1, (1 << 8) | 1, 7], Err(Error::MalformedTopology)),
        ] {
            assert_eq!(
                ExtendedIdentity::describe(IdentitySource::Topology { leaf, registers }),
                expected
            );
        }
    }
    let source = IdentitySource::AmdExtended([0x107, 0, 0, 0]);
    let described = ExtendedIdentity::describe(source).unwrap().unwrap();
    assert_eq!(described.source(), source);
    assert_eq!(legacy_apic_id(7 << 24, Some(described)), None);
    assert_eq!(legacy_apic_id(7 << 24, None), Some(7));
}
