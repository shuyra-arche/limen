use super::{DeviceAccess, DeviceFormat, ExternalAddress, Format};
use limen_treaty::model::PhysicalAddress;

#[test]
fn existing_modes_and_leaf_encoding_reject_invalid_addresses() {
    for levels in 0..=u8::MAX {
        let format = Format::new(levels);
        assert_eq!(format.is_some(), (1..=3).contains(&levels));
        let Some(format) = format else {
            continue;
        };
        let physical = PhysicalAddress::new(0x1000);
        assert_eq!(
            format.root(physical),
            Some(0x1000 | (u64::from(levels) << 9) | 3 | (3 << 61))
        );
        assert_eq!(
            format.read_write_leaf(physical),
            Some(0x1000 | (3 << 61) | 1)
        );
        for address in [0, 1, 0x1001, 1 << 52, u64::MAX] {
            let address = PhysicalAddress::new(address);
            assert_eq!(format.root(address), None);
            assert_eq!(format.read_write_leaf(address), None);
        }
    }
}

#[test]
fn owned_tree_entries_preserve_the_dma_direction_and_walk_depth() {
    let frame = PhysicalAddress::new(0x8000);
    for levels in 1..=3 {
        let format = Format::new(levels).unwrap();
        let extent = 1u64 << (12 + levels * 9);
        assert!(format.accepts_iova(ExternalAddress::new(extent - 1)));
        assert!(!format.accepts_iova(ExternalAddress::new(extent)));
        assert_eq!(format.branch_word(0, frame), None);
        assert_eq!(format.branch_word(usize::from(levels), frame), None);
        for level in 1..levels {
            assert_eq!(
                format.branch_word(usize::from(level), frame),
                Some(0x8001 | (u64::from(level) << 9) | (3 << 61))
            );
        }
        for (access, bits) in [
            (DeviceAccess::Read, 1),
            (DeviceAccess::Write, 2),
            (DeviceAccess::ReadWrite, 3),
        ] {
            assert_eq!(format.leaf_word(frame, access), Some(0x8001 | (bits << 61)));
        }
    }
}
