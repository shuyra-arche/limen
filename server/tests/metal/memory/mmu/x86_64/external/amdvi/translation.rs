use super::Format;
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
