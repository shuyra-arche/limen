use core::mem::MaybeUninit;

use limen_treaty::model::{ByteLength, ByteOffset, ByteRange, PhysicalAddress, PhysicalRange};

use super::{Error, MappedRange, RetainedRange};

fn retained(bytes: &mut [MaybeUninit<u8>]) -> RetainedRange<'_> {
    let physical = PhysicalAddress::new(bytes.as_ptr().addr() as u64)
        .range(ByteLength::new(bytes.len() as u64))
        .unwrap();
    unsafe { MappedRange::new(physical, bytes) }
        .unwrap()
        .into_retained()
}

fn span(len: u64) -> ByteRange {
    ByteRange::new(ByteOffset::new(0), ByteOffset::new(len)).unwrap()
}

#[test]
fn subdivided_retained_views_keep_the_original_coordinates_and_bytes() {
    let mut bytes = [MaybeUninit::new(0x5a); 16];
    // Model a nonidentity CPU relationship: retain the supplied byte pointer
    // independently of the physical coordinate. This is not a hardware test.
    let base = bytes.as_ptr().addr();
    let physical = PhysicalAddress::new(0x1000)
        .range(ByteLength::new(bytes.len() as u64))
        .unwrap();
    let original = unsafe { MappedRange::new(physical, &mut bytes) }
        .unwrap()
        .into_retained();
    let boundary = physical.start().advance(ByteLength::new(5)).unwrap();
    let (first, tail) = physical.split(boundary).unwrap();
    let (middle, last) = tail
        .split(boundary.advance(ByteLength::new(6)).unwrap())
        .unwrap();
    let (original, error) = original.split_many([first, tail, last]).err().unwrap();
    assert_eq!(error, Error::Split);
    assert_eq!(original.physical(), physical);
    let [left, middle, right] = original.split_many([first, middle, last]).ok().unwrap();
    assert_eq!(left.physical(), first);
    assert_eq!(right.physical(), last);
    assert!(middle.bytes_in(span(7)).is_none());
    // Check that a view moves the virtual and physical positions together.
    unsafe { middle.bytes_in(span(6)).unwrap().clear() };

    assert!(left.merged_range(&right).is_none());
    let (left, right, error) = left.merge(right).err().unwrap();
    assert_eq!(error, Error::Range);
    assert_eq!(left.physical(), first);
    assert_eq!(right.physical().end(), physical.end());
    let (right, middle, error) = right.merge(middle).err().unwrap();
    assert_eq!(error, Error::Range);
    let suffix = middle.merge(right).ok().unwrap();
    assert_eq!(left.merged_range(&suffix), Some(physical));
    let mut whole = unsafe { left.merge(suffix).ok().unwrap().into_exclusive() };
    assert_eq!(whole.physical(), physical);
    assert_eq!(whole.address(), base);
    for (index, byte) in whole.bytes().iter().enumerate() {
        let expected = if (5..11).contains(&index) { 0 } else { 0x5a };
        assert_eq!(unsafe { byte.assume_init() }, expected);
    }
}

#[test]
fn independently_retained_adjacent_borrows_do_not_regroup() {
    let mut bytes = [MaybeUninit::new(0x36); 12];
    let (left, right) = bytes.split_at_mut(5);
    let left = retained(left);
    let right = retained(right);
    assert_eq!(left.physical().end(), right.physical().start());
    assert_eq!(left.merged_range(&right), None);
    let (left, right, error) = left.merge(right).err().unwrap();
    assert_eq!(error, Error::Range);
    assert_eq!(unsafe { left.into_exclusive() }.length(), 5);
    assert_eq!(unsafe { right.into_exclusive() }.length(), 7);
}

#[test]
fn multiway_retention_requires_an_exact_ordered_partition() {
    let mut bytes = [MaybeUninit::new(0x37); 16];
    let original = retained(&mut bytes);
    let physical = original.physical();
    let first_end = physical.start().advance(ByteLength::new(3)).unwrap();
    let second_end = physical.start().advance(ByteLength::new(10)).unwrap();
    let first = PhysicalRange::new(physical.start(), first_end).unwrap();
    let second = PhysicalRange::new(first_end, second_end).unwrap();
    let third = PhysicalRange::new(second_end, physical.end()).unwrap();

    let (original, error) = original.split_many([first, third, second]).err().unwrap();
    assert_eq!(error, Error::Split);
    let (original, error) = original.split_many([first, first, third]).err().unwrap();
    assert_eq!(error, Error::Split);
    let (original, error) = original.split_many([first, second]).err().unwrap();
    assert_eq!(error, Error::Split);
    assert_eq!(original.physical(), physical);

    let [first, second, third] = original.split_many([first, second, third]).ok().unwrap();
    assert!(first.snapshot().append(third.snapshot()).is_none());
    let combined = first
        .snapshot()
        .append(second.snapshot())
        .unwrap()
        .append(third.snapshot())
        .unwrap();
    assert_eq!(combined.physical(), physical);
    unsafe { second.bytes_in(span(7)).unwrap().clear() };
    let restored = first.merge(second).ok().unwrap().merge(third).ok().unwrap();
    assert_eq!(restored.physical(), physical);
    let mut restored = unsafe { restored.into_exclusive() };
    for (index, byte) in restored.bytes().iter().enumerate() {
        let expected = if (3..10).contains(&index) { 0 } else { 0x37 };
        assert_eq!(unsafe { byte.assume_init() }, expected);
    }
}
