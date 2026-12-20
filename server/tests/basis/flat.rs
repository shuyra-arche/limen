use super::*;
use crate::utils::index::lane::RegionStorage;
use metal::model::ByteOffset;
use std::boxed::Box;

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
fn exact_lookup_rejects_an_old_position_after_a_move_out_and_back() {
    struct Entry(PageRange, u32);
    impl Ranged for Entry {
        type Coordinate = PageOffset;
        fn range(&self) -> PageRange {
            self.0
        }
    }
    let storage = || Box::leak(Box::new(RegionStorage::<Entry, 1>::new()));
    let mut a = Lane::new(Some(1usize), storage()).unwrap();
    let mut b = Lane::new(Some(2usize), storage()).unwrap();
    let range = PageRange::new(PageOffset::new(1), PageOffset::new(2)).unwrap();
    let put = |lane: &mut Lane<Option<usize>, Entry>, entry: Entry| {
        let key = lane.records().next_key().unwrap();
        let at = HeldAt::at(key.scope().unwrap(), (range.start(), key.local()));
        lane.publish(key, lane.position(range).unwrap(), entry);
        at
    };
    let first = put(&mut a, Entry(range, 42));
    let moved = put(&mut b, a.remove(first.in_lane()));
    assert!(first.lookup(&b).is_none());
    let again = put(&mut a, b.remove(moved.in_lane()));
    assert_ne!(first, again);
    assert!(first.lookup_mut(&mut a).is_none());
    let mut wrong = again;
    wrong.start = PageOffset::new(0);
    assert!(wrong.lookup(&a).is_none());
    assert_eq!(again.lookup(&a).unwrap().1, 42);
}
