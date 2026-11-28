use core::mem::MaybeUninit;

use limen_treaty::model::{ByteLength, ByteOffset, ByteRange, PhysicalAddress};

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
    let original = retained(&mut bytes);
    let physical = original.physical();
    let split_offset = ByteLength::new(5);
    let (first, tail) = original.split_ranges(split_offset).unwrap();
    let (original, error) = original.split(ByteLength::new(16)).err().unwrap();
    assert_eq!(error, Error::Split);
    assert_eq!(original.physical(), physical);
    let (left, suffix) = original.split(split_offset).ok().unwrap();
    assert_eq!(left.physical(), first);
    assert_eq!(suffix.physical(), tail);
    let (middle, right) = suffix.split(ByteLength::new(6)).ok().unwrap();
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
    assert_eq!(whole.address(), physical.start().get() as usize);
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
