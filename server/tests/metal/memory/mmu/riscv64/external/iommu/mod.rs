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
