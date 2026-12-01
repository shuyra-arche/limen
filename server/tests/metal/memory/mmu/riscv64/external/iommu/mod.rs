use super::{Directory, Error, registers::DirectoryWord};
use limen_treaty::model::PhysicalAddress;

#[test]
fn directory_readback_checks_the_installed_root() {
    let previous = DirectoryWord((1 << 54) | 1);
    let target = match previous.one(PhysicalAddress::new(0x9ab_000), 48) {
        Ok(target) => target,
        Err(error) => panic!("valid directory address: {error:?}"),
    };
    assert_eq!(target.mode(), Directory::One);
    assert_eq!(target.root(), Some(PhysicalAddress::new(0x9ab_000)));
    assert_eq!(target.0 >> 54, previous.0 >> 54);
    assert!(!DirectoryWord(target.0 ^ (1 << 10)).confirms(target));
    assert!(target.confirms(target));

    let off = target.off();
    assert_eq!(off.mode(), Directory::Off);
    assert_eq!(off.0 & !0xf, target.0 & !0xf);
    assert!(DirectoryWord(off.0 ^ (1 << 10)).confirms(off));
    assert!(!off.confirms(target));
}

#[test]
fn directory_rejects_unaligned_and_out_of_range_roots() {
    let previous = DirectoryWord(0);
    assert!(matches!(
        previous.one(PhysicalAddress::new(0x123), 48),
        Err(Error::Address)
    ));
    assert!(matches!(
        previous.one(PhysicalAddress::new(1 << 38), 38),
        Err(Error::Address)
    ));
    assert!(matches!(
        previous.one(PhysicalAddress::new(1 << 56), 64),
        Err(Error::Address)
    ));
}

#[test]
fn description_keeps_the_original_capability_and_control_words() {
    use super::Description;

    assert!(matches!(
        Description::describe(0x11, 0),
        Err(Error::Version)
    ));
    for bits in 0..64u64 {
        for features in 0..8 {
            for control in [0x100, 0x101] {
                let caps = (1 << 63)
                    | (bits << 32)
                    | ((features & 1) << 9)
                    | ((features & 2) << 21)
                    | ((features & 4) << 29)
                    | 0x10;
                let description = Description::describe(caps, control).unwrap();
                assert_eq!(description.source(), (caps, control));
                let profile = description.profile(Directory::One);
                assert_eq!(profile.sv39, features & 1 != 0);
                assert_eq!(profile.extended_context, features & 2 != 0);
                assert_eq!(profile.debug_translation, features & 4 != 0);
                assert_eq!(profile.address_bits, bits as u32);
                assert_eq!(profile.little_endian_tables, control & 1 == 0);
                assert_eq!(
                    description.profile(Directory::Off).directory,
                    Directory::Off
                );
            }
        }
    }
}

#[test]
fn first_stage_tables_check_native_format_geometry_and_exact_bounds() {
    use super::{Profile, translation::Sv39};
    use crate::metal::memory::mmu::treaty::TableFormat;
    use core::mem::MaybeUninit;
    let profile = Profile {
        sv39: true,
        sv39x4: false,
        debug_translation: false,
        extended_context: false,
        little_endian_tables: true,
        address_bits: 32,
        directory: Directory::One,
    };
    let format = Sv39::from_profile(profile).unwrap();
    for unsupported in [
        Profile {
            sv39: false,
            ..profile
        },
        Profile {
            little_endian_tables: false,
            ..profile
        },
        Profile {
            address_bits: 11,
            ..profile
        },
    ] {
        assert_eq!(Sv39::from_profile(unsupported), Err(Error::Mode));
    }
    let last = PhysicalAddress::new(0xffff_f000);
    for level in 0..3 {
        let layout = format.layout(level).unwrap();
        assert_eq!(
            (layout.bytes.get(), layout.alignment, layout.entries),
            (4096, 4096, 512)
        );
        assert!(format.addresses_table(level, last));
        assert!(!format.addresses_table(level, PhysicalAddress::new(1_u64 << 32)));
        assert!(!format.addresses_table(level, PhysicalAddress::new(3)));
    }
    assert!(format.layout(3).is_none());
    assert_eq!(format.branch(0, last), None);
    let branch = profile.branch(last).unwrap();
    assert!(format.matches_branch(2, last, branch));
    assert!(!format.matches_branch(1, last, branch | 2));
    let mut bytes = [MaybeUninit::new(0xff); 4096];
    assert!(!format.initialize(1, &mut bytes[..4095]));
    assert!(format.initialize(1, &mut bytes));
    assert!(format.private_entry(1, &mut bytes, 512).is_none());
    let entry = format.private_entry(1, &mut bytes, 511).unwrap();
    assert_eq!(unsafe { Sv39::read_private(entry) }, 0);
    Sv39::write_private(entry, branch);
    assert_eq!(unsafe { Sv39::read_private(entry) }, branch);
}
