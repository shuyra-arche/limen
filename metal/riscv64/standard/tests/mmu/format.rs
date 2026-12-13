use crate::mmu::Translation;
use crate::mmu::format::Descriptors;
use metal::memory::mmu::internal::riscv64::context::Satp;
use metal::memory::mmu::{
    internal::riscv64::{context::Context, format::Format},
    treaty::LeafAccess,
};
use metal::model::{InternalAddress, InternalRange, PageSize, PhysicalAddress};

#[test]
fn indexes_both_canonical_ranges_at_every_supported_level() {
    let sizes = [1 << 12, 1 << 21, 1 << 30, 1 << 39, 1 << 48];
    for (mode, bits, levels) in [
        (Format::Sv39, 39, 3),
        (Format::Sv48, 48, 4),
        (Format::Sv57, 57, 5),
    ] {
        let half = 1_u64 << (bits - 1);
        let high = u64::MAX - (half - 1);
        assert_eq!(mode.virtual_bits(), bits);
        assert_eq!(mode.levels(), levels);
        for (level, &size) in sizes[..levels].iter().enumerate() {
            assert_eq!(mode.leaf_size(level), PageSize::new(size));
            assert_eq!(
                mode.index(InternalAddress::new(half - 1), level),
                Some(if level == levels - 1 { 255 } else { 511 })
            );
            assert_eq!(
                mode.index(InternalAddress::new(high), level),
                Some(if level == levels - 1 { 256 } else { 0 })
            );
            assert_eq!(mode.index(InternalAddress::new(u64::MAX), level), Some(511));
            assert_eq!(mode.index(InternalAddress::new(half), level), None);
            assert_eq!(mode.index(InternalAddress::new(high - 1), level), None);
        }
        assert_eq!(mode.leaf_size(levels), None);
        assert_eq!(mode.index(InternalAddress::new(0), levels), None);
    }
}

#[test]
fn encodes_aligned_leaves_and_rejects_unrepresentable_inputs() {
    let width_end = PhysicalAddress::new(1 << 56);
    let physical = PhysicalAddress::new((1 << 56) - (1 << 12));
    let unaligned = PhysicalAddress::new(physical.get() + 1);
    let permissions = [
        (LeafAccess::ReadOnly, 0x43),
        (LeafAccess::ReadWrite, 0xc7),
        (LeafAccess::ReadExecute, 0x4b),
    ];
    assert_eq!(Format::branch(physical), Some((physical.get() >> 2) | 1));
    assert_eq!(Format::branch(width_end), None);
    assert_eq!(Format::branch(unaligned), None);

    for (mode, satp) in [(Format::Sv39, 8), (Format::Sv48, 9), (Format::Sv57, 10)] {
        let context = Context::paged_with::<Translation>(mode, physical).unwrap();
        assert_eq!(context.bits(), (satp << 60) | physical.get() >> 12);
        assert_eq!(
            Context::from_bits_with::<Translation>(context.bits()),
            Some(context)
        );
        assert_eq!(Translation::decode(context.bits()), Some((mode, physical)));
        assert_eq!(Context::paged_with::<Translation>(mode, width_end), None);
        assert_eq!(Context::paged_with::<Translation>(mode, unaligned), None);
        assert_eq!(
            Context::from_bits_with::<Translation>(context.bits() | (1 << 44)),
            None
        );
        for level in 0..mode.levels() {
            let size = mode.leaf_size(level).unwrap().get();
            for (permission, flags) in permissions {
                let address = PhysicalAddress::new(size);
                assert_eq!(
                    mode.leaf(address, level, permission),
                    Some((size >> 2) | flags)
                );
                assert_eq!(
                    mode.leaf(PhysicalAddress::new(size / 2), level, permission),
                    None
                );
                assert_eq!(mode.leaf(width_end, level, permission), None);
            }
        }
        assert_eq!(
            mode.leaf(physical, mode.levels(), LeafAccess::ReadOnly),
            None
        );
    }

    assert_eq!(
        Context::from_bits_with::<Translation>(0),
        Some(Context::BARE)
    );
    assert_eq!(Translation::decode(Context::BARE.bits()), None);
    assert_eq!(Context::from_bits_with::<Translation>(1), None);
    assert_eq!(Context::from_bits_with::<Translation>(11 << 60), None);
}

#[test]
fn canonical_ranges_check_occupied_bytes_and_reject_the_hole() {
    for mode in [Format::Sv39, Format::Sv48, Format::Sv57] {
        let half = 1_u64 << (mode.virtual_bits() - 1);
        let high = u64::MAX - (half - 1);
        let range = |first, end| {
            InternalRange::new(InternalAddress::new(first), InternalAddress::new(end)).unwrap()
        };
        assert!(mode.is_canonical_range(range(0, half)));
        assert!(mode.is_canonical_range(range(high, u64::MAX)));
        assert!(!mode.is_canonical_range(range(0, half + 1)));
        assert!(!mode.is_canonical_range(range(half, high)));
        assert!(!mode.is_canonical_range(range(half - 1, high + 1)));
        assert!(!mode.is_canonical_range(range(high - 1, high + 1)));
    }
}

#[test]
fn sv39_user_page_changes_only_the_user_permission_bit() {
    let page = PhysicalAddress::new(0x8040_0000);
    for (access, flags) in [
        (LeafAccess::ReadOnly, 0x53),
        (LeafAccess::ReadWrite, 0xd7),
        (LeafAccess::ReadExecute, 0x5b),
    ] {
        assert_eq!(
            Format::Sv39.user_page(page, access),
            Some((page.get() >> 2) | flags)
        );
        assert_eq!(
            Format::Sv39.user_page(page, access),
            Format::Sv39.leaf(page, 0, access).map(|leaf| leaf | 16)
        );
        assert_eq!(
            Format::Sv39.user_page(PhysicalAddress::new(page.get() + 1), access),
            None
        );
        assert_eq!(
            Format::Sv39.user_page(PhysicalAddress::new(1 << 56), access),
            None
        );
        assert_eq!(Format::Sv48.user_page(page, access), None);
        assert_eq!(Format::Sv57.user_page(page, access), None);
    }
}

#[test]
fn bound_table_retains_its_profile_and_rejects_other_control_types() {
    use crate::mmu::format::internal;
    use metal::memory::mmu::treaty::TableFormat;
    for profile in [Format::Sv39, Format::Sv48, Format::Sv57] {
        let table = internal(profile);
        assert_eq!(table.profile::<Format>(), Some(profile));
        assert_eq!(table.profile::<u8>(), None);
        assert_eq!(table, internal(profile));
        assert!(table.layout(profile.levels() - 1).is_some());
        assert!(table.layout(profile.levels()).is_none());
    }
    assert_ne!(internal(Format::Sv39), internal(Format::Sv48));
}
