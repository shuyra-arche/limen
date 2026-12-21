use super::*;
use metal::model::ByteOffset;

#[test]
fn local_bytes_select_only_touched_pages_without_wrapping_a_logical_coordinate() {
    let layout = Layout::new(PageCount::new(9), PageSize::new(4096).unwrap());
    let at = PageOffset::new;
    let bytes = |first, end| ByteRange::new(ByteOffset::new(first), ByteOffset::new(end)).unwrap();
    let pages = |first, end| PageRange::new(at(first), at(end));
    assert_eq!(layout.place(at(7), ByteLength::new(4097)), pages(7, 9));
    assert_eq!(layout.place(at(8), ByteLength::new(4097)), None);
    assert_eq!(layout.select(at(7), bytes(4095, 4096)), pages(7, 8));
    assert_eq!(layout.select(at(7), bytes(4095, 4097)), pages(7, 9));
    assert_eq!(layout.select(at(7), bytes(4096, 4097)), pages(8, 9));
    assert_eq!(layout.select(at(u64::MAX), bytes(0, 1)), None);
}

#[test]
fn a_local_position_preserves_its_page_and_generation_across_projection() {
    use crate::utils::identity::treaty::Generation;
    let start = PageOffset::new(7);
    let key = Key::single((), Generation::FIRST);
    let at = HeldAt::at(1usize, (start, key));
    assert_eq!(at.local(), (start, key));
    assert_eq!(at.in_lane(), key.in_scope(Some(1)));
    let other = HeldAt::at(2usize, at.local());
    assert_eq!(other.start, start);
    assert_ne!(other, at);
    assert_ne!(other.in_lane(), at.in_lane());
}
