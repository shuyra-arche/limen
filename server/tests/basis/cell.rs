use super::*;
use metal::model::PhysicalAddress;

#[test]
fn cell_translation_checks_the_entire_byte_window_at_both_address_limits() {
    let bytes = |a, b| ByteRange::new(ByteOffset::new(a), ByteOffset::new(b)).unwrap();
    let addresses =
        |a, b| PhysicalRange::new(PhysicalAddress::new(a), PhysicalAddress::new(b)).unwrap();
    for base in [0, 19, u64::MAX - 8] {
        let extent = addresses(base, base + 8);
        assert_eq!(full_range(extent), bytes(0, 8));
        assert_eq!(physical(extent, bytes(0, 8)), Some(extent));
        assert_eq!(
            physical(extent, bytes(7, 8)),
            Some(addresses(base + 7, base + 8))
        );
        assert_eq!(physical(extent, bytes(7, 9)), None);
        assert_eq!(physical(extent, bytes(8, 9)), None);
    }
}

#[test]
fn an_equal_range_and_a_reused_position_do_not_identify_the_same_cell() {
    static HOMES: [u8; 2] = [0; 2];
    let cell = |storage, generation| Cell {
        position: Location {
            storage,
            generation,
        },
        range: PhysicalRange::new(PhysicalAddress::new(1), PhysicalAddress::new(9)).unwrap(),
    };
    let first = cell(&HOMES[0], Generation::FIRST);
    let other = cell(&HOMES[1], Generation::FIRST);
    let next = cell(
        &HOMES[0],
        Generation::next(Some(Generation::FIRST)).unwrap(),
    );
    assert_eq!(first.range, other.range);
    assert_ne!(first.id(), other.id());
    assert_eq!(first.id().slot, next.id().slot);
    assert_ne!(first.id(), next.id());
}
