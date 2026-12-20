use super::{Lane, Ranged, RegionStorage};
use limen_treaty::model::{PageOffset, PageRange};
use std::{
    boxed::Box,
    panic::{AssertUnwindSafe, catch_unwind},
};

struct Region(PageRange);
impl Ranged for Region {
    type Coordinate = PageOffset;

    fn range(&self) -> PageRange {
        self.0
    }
}

#[test]
fn sparse_ranges_exclude_intersections_and_reuse_only_exact_positions() {
    let point = PageOffset::new;
    let range = |first, limit| PageRange::new(point(first), point(limit)).unwrap();
    let storage = Box::leak(Box::new(RegionStorage::<Region, 4>::new()));
    let mut lane = Lane::new(1usize, storage).unwrap();
    let ranges = [
        range(6, 9),
        range(4, 6),
        range(0, 2),
        range(u64::MAX - 1, u64::MAX),
    ];
    let keys = ranges.map(|r| {
        let key = lane.next_key().unwrap();
        let position = lane.position(r).unwrap();
        assert_eq!(position.range(), r);
        let record = Region(position.range());
        lane.publish(key, position, record);
        key
    });

    // The least start at or after a point can differ from its containing record.
    // Compare both searches and every small interval with the unordered originals.
    for i in (0..=10).chain([u64::MAX - 2, u64::MAX - 1, u64::MAX]) {
        let p = point(i);
        let containing = ranges.iter().position(|r| r.contains(p));
        assert_eq!(
            lane.containing(p).map(|(key, _)| key),
            containing.map(|at| keys[at])
        );
        let next = ranges
            .iter()
            .filter(|r| r.start() >= p)
            .min_by_key(|r| r.start());
        assert_eq!(lane.lower_bound(p).map(|(_, r)| &r.0), next);
        for j in i.saturating_add(1)..=10 {
            let query = range(i, j);
            let conflict = ranges.iter().any(|r| r.overlaps(query));
            assert_eq!(lane.position(query).is_err(), conflict);
            assert_eq!(lane.conflict(query).is_some(), conflict);
            // Include windows that cut a record and cursors outside the window.
            // Only whole records participate, including one at the exact end.
            for start in 0..=11 {
                let mut cursor = point(start);
                let original = cursor;
                let expected = ranges
                    .iter()
                    .copied()
                    .filter(|r| query.covers(*r))
                    .min_by_key(|r| (r.start() < original, r.start()));
                let selected = lane.next_after(&mut cursor, Some(query));
                assert_eq!(selected.map(|(_, r)| r.0), expected);
                assert_eq!(cursor, expected.map_or(original, |r| r.end()));
            }
        }
    }

    let mut end = point(u64::MAX);
    for _ in 0..2 {
        assert_eq!(
            lane.next_after(&mut end, Some(ranges[3])).unwrap().0,
            keys[3]
        );
        assert_eq!(end, point(u64::MAX));
    }

    // The central range has two neighbors. Removing it can rotate the tree.
    // A failed overlap leaves the prepaid successor available for an exact fit.
    assert_eq!(lane.remove(keys[1]).0, ranges[1]);
    let successor = lane.next_key().unwrap();
    assert_eq!(keys[1].slot(), successor.slot());
    assert_ne!(keys[1], successor);
    assert!(lane.position(range(2, 7)).is_err());
    assert_eq!(lane.next_key(), Ok(successor));
    let replacement = range(2, 6);
    lane.publish(
        successor,
        lane.position(replacement).unwrap(),
        Region(replacement),
    );
    assert!(lane.get(keys[1]).is_none());
    assert_eq!(lane.containing(point(2)).unwrap().0, successor);
    assert_eq!(lane.containing(point(6)).unwrap().0, keys[0]);
    assert_eq!(lane.first().unwrap().0, keys[2]);
    for key in [successor, keys[0], keys[2], keys[3]] {
        lane.remove(key);
    }
    assert!(lane.is_empty());
    assert!(lane.first().is_none());
}

#[test]
fn an_insertion_cannot_publish_a_different_interval_or_consume_its_key() {
    let range = |end| PageRange::new(PageOffset::new(1), PageOffset::new(end)).unwrap();
    let storage = Box::leak(Box::new(RegionStorage::<Region, 1>::new()));
    let mut lane = Lane::new((), storage).unwrap();
    let key = lane.next_key().unwrap();
    let insertion = lane.position(range(3)).unwrap();
    let mismatch = catch_unwind(AssertUnwindSafe(|| {
        lane.publish(key, insertion, Region(range(4)))
    }));
    assert!(mismatch.is_err());
    assert!(lane.is_empty());
    assert_eq!(lane.next_key(), Ok(key));
    lane.publish(key, lane.position(range(3)).unwrap(), Region(range(3)));
    assert_eq!(lane.remove(key).0, range(3));
}

#[test]
fn independent_lanes_allow_containment_and_reuse_without_replacing_the_enclosing_record() {
    let mut outer = Lane::new((), Box::leak(Box::new(RegionStorage::<Region, 1>::new()))).unwrap();
    let mut inner = Lane::new((), Box::leak(Box::new(RegionStorage::<Region, 2>::new()))).unwrap();
    let point = PageOffset::new;
    let range = |start, end| PageRange::new(point(start), point(end)).unwrap();
    let reserved = range(1, 8);
    let parent = outer.next_key().unwrap();
    outer.publish(parent, outer.position(reserved).unwrap(), Region(reserved));
    let [left, right] = [range(2, 5), range(5, 8)].map(|child| {
        assert_eq!(outer.conflict(child), Some(reserved));
        let key = inner.next_key().unwrap();
        inner.publish(key, inner.position(child).unwrap(), Region(child));
        key
    });
    assert!(inner.position(range(4, 6)).is_err());
    assert!(inner.containing(point(1)).is_none());
    assert_eq!(inner.remove(left).0, range(2, 5));
    let again = inner.next_key().unwrap();
    inner.publish(
        again,
        inner.position(range(2, 5)).unwrap(),
        Region(range(2, 5)),
    );
    assert!(inner.get(left).is_none());
    assert_eq!(inner.containing(point(2)).unwrap().0, again);
    assert_eq!(inner.containing(point(5)).unwrap().0, right);
    assert_eq!(outer.containing(point(5)).unwrap().0, parent);
    assert_eq!(outer.remove(parent).0, reserved);
    assert_eq!(inner.remove(right).0, range(5, 8));
    assert_eq!(inner.remove(again).0, range(2, 5));
}

#[test]
fn a_reused_local_key_cannot_cross_scopes() {
    let range = PageRange::new(PageOffset::new(2), PageOffset::new(5)).unwrap();
    let storage = Box::leak(Box::new(RegionStorage::<Region, 1>::new()));
    let mut lane = Lane::new(1usize, storage).unwrap();
    let old = lane.next_key().unwrap();
    lane.publish(old, lane.position(range).unwrap(), Region(range));

    assert!(lane.advance_empty_scope(2).is_err());
    assert_eq!(lane.scope(), 1);
    assert_eq!(lane.containing(range.start()).unwrap().0, old);
    assert_eq!(lane.remove(old).0, range);

    lane.advance_empty_scope(2).unwrap();
    let new = lane.next_key().unwrap();
    assert_eq!(old.local(), new.local());
    assert_eq!(new.scope(), 2);
    lane.publish(new, lane.position(range).unwrap(), Region(range));
    assert!(lane.get(old).is_none());
    assert!(lane.get_mut(old).is_none());
    assert_eq!(lane.get(new).unwrap().0, range);
    assert_eq!(lane.remove(new).0, range);
    assert!(lane.advance_empty_scope(1).is_err());
}
