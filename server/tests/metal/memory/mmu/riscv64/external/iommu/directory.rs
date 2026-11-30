use super::{Context, Directory, DirectoryWord, Error, Page, Profile, Table};
use limen_treaty::model::PhysicalAddress;

#[test]
fn basic_and_extended_contexts_use_their_own_directory_boundaries() {
    let basic = Profile {
        sv39: true,
        sv39x4: false,
        debug_translation: false,
        extended_context: false,
        little_endian_tables: true,
        address_bits: 56,
        directory: Directory::One,
    };
    let extended = Profile {
        extended_context: true,
        ..basic
    };
    for (profile, capacity, last_context) in [(basic, 128, 508..512), (extended, 64, 504..512)] {
        assert_eq!(Page::capacity(profile), capacity);
        assert_eq!(
            Page::context_words(profile, capacity as u32 - 1),
            Ok(last_context)
        );
        assert_eq!(
            Page::context_words(profile, capacity as u32),
            Err(Error::Address)
        );
    }
    let context = Context {
        device: 63,
        root: PhysicalAddress::new(0x3000),
        pscid: 0x12345,
    };
    let expected = [1, 0, 0x12345_000, (8 << 60) | 3];
    assert_eq!(context.words(basic), Ok(expected));
    assert_eq!(context.words(extended), Ok(expected));
}

#[test]
fn cutoff_keeps_the_requester_and_its_slot_until_original_retirement() {
    use super::{Binding, DeviceOrder, Sequence};
    use std::boxed::Box;

    let profile = Profile {
        sv39: true,
        sv39x4: false,
        debug_translation: false,
        extended_context: true,
        little_endian_tables: true,
        address_bits: 48,
        directory: Directory::Off,
    };
    let page = Box::leak(Box::new(Page::EMPTY));
    let mut records = [None; 2];
    let mut sequence = Sequence::FRESH;
    let scope = PhysicalAddress::new(0x1_0000);
    let mut table = Table::admit(
        page,
        PhysicalAddress::new(0x1000),
        &mut records,
        profile,
        DirectoryWord(0),
    )
    .unwrap();
    let original = Binding::new(
        scope,
        sequence.next().unwrap(),
        Context {
            device: 56,
            root: PhysicalAddress::new(0x3000),
            pscid: 1,
        },
    );
    let order = DeviceOrder::simulated();
    let entry = table.entry(profile, original.context).unwrap();
    table.publish(entry, original, &order);
    assert_eq!(table.binding(56), Some(original));
    assert!(matches!(
        table.entry(
            profile,
            Context {
                device: 63,
                root: PhysicalAddress::new(0x5000).into(),
                ..original.context
            }
        ),
        Err(Error::Mode)
    ));
    assert!(matches!(
        table.entry(
            profile,
            Context {
                device: 64,
                ..original.context
            }
        ),
        Err(Error::Address)
    ));
    table.block(profile, original, &order);
    assert_eq!(table.binding(56), Some(original));
    assert!(matches!(
        table.entry(profile, original.context),
        Err(Error::Mode)
    ));
    table.retire(profile, original, &order);
    assert_eq!(table.binding(56), None);
    let replacement = Binding {
        generation: sequence.next().unwrap(),
        ..original
    };
    let entry = table.entry(profile, replacement.context).unwrap();
    table.publish(entry, replacement, &order);
    assert_ne!(table.binding(56), Some(original));
    assert_eq!(table.binding(56), Some(replacement));
}

#[test]
fn nested_roots_and_tags_preserve_both_address_spaces() {
    use super::{Binding, DeviceOrder};
    use crate::metal::memory::mmu::external::iommu::{
        Description,
        translation::{GuestPage, Roots},
    };
    use std::boxed::Box;

    let caps = 0x10 | (48u64 << 32) | (1 << 9) | (1 << 17);
    let profile = |caps, fctl| {
        Description::describe(caps, fctl)
            .unwrap()
            .profile(Directory::Off)
    };
    let host = PhysicalAddress::new(0x4000);
    let guest = GuestPage::new(1 << 39).unwrap();
    let context = Context {
        device: 1,
        pscid: 7,
        root: Roots::Nested {
            first: guest,
            second: host,
            gscid: 9,
        },
    };
    assert_eq!(
        context.words(profile(caps, 0)),
        Ok([1, (8 << 60) | (9 << 44) | 4, 7 << 12, (8 << 60) | (1 << 27)])
    );
    for (caps, fctl) in [
        (caps & !(1 << 9), 0),
        (caps & !(1 << 17), 0),
        (caps, 1),
        (caps, 4),
    ] {
        assert_eq!(context.words(profile(caps, fctl)), Err(Error::Mode));
    }
    assert_eq!(GuestPage::new(1 << 41), Err(Error::Address));
    assert_eq!(GuestPage::new(1), Err(Error::Address));
    let nested = |gscid, second, first| Context {
        device: 2,
        root: Roots::Nested {
            first,
            second: PhysicalAddress::new(second),
            gscid,
        },
        ..context
    };
    assert_eq!(
        nested(9, 0x5000, guest).words(profile(caps, 0)),
        Err(Error::Address)
    );
    assert_eq!(
        nested(9, 1 << 48, guest).words(profile(caps, 0)),
        Err(Error::Address)
    );
    let profile = profile(caps, 0);
    let mut records = [None; 2];
    let mut table = Table::admit(
        Box::leak(Box::new(Page::EMPTY)),
        PhysicalAddress::new(0x1000),
        &mut records,
        profile,
        DirectoryWord(0),
    )
    .unwrap();
    let binding = Binding::new(host, 1, context);
    let entry = table.entry(profile, context).unwrap();
    table.publish(entry, binding, &DeviceOrder::simulated());
    for other in [
        nested(9, 0x8000, guest),
        nested(9, 0x4000, GuestPage::new(0).unwrap()),
    ] {
        assert!(matches!(table.entry(profile, other), Err(Error::Mode)));
    }
    assert!(table.entry(profile, nested(9, 0x4000, guest)).is_ok());
    assert!(table.entry(profile, nested(10, 0x8000, guest)).is_ok());
    table.block(profile, binding, &DeviceOrder::simulated());
    assert!(matches!(
        table.entry(profile, nested(9, 0x8000, guest)),
        Err(Error::Mode)
    ));
    table.retire(profile, binding, &DeviceOrder::simulated());
    assert!(table.entry(profile, nested(9, 0x8000, guest)).is_ok());
}
