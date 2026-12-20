use super::*;
use std::boxed::Box;

#[test]
fn a_bounded_pass_only_reclaims_the_one_accepted_candidate() {
    use Discovery::{End, Found, More};
    let mut visited = 0;
    let mut step = |candidate: Discovery<usize>| {
        candidate.try_filter_map(|position| {
            visited += 1;
            match position {
                0 => Ok(None),
                1 => Err("busy"),
                other => Ok(Some(other * 2)),
            }
        })
    };
    assert_eq!(step(More), Ok(More));
    assert_eq!(step(End), Ok(End));
    assert_eq!(step(Found(0)), Ok(More));
    assert_eq!(step(Found(1)), Err("busy"));
    assert_eq!(step(Found(2)), Ok(Found(4)));
    assert_eq!(visited, 3);
}

fn verify(tree: &Tree, live: &[bool; 7]) {
    fn walk(
        tree: &Tree,
        slot: Option<Slot>,
        parent: Option<Slot>,
        seen: &mut [bool; 7],
        low: usize,
        high: usize,
    ) -> usize {
        let Some(slot) = slot else {
            return 1;
        };
        let index = slot.index();
        assert!(low <= index && index < high);
        assert!(!core::mem::replace(&mut seen[index], true));
        let link = tree.link(slot);
        assert_eq!(link.parent, parent);
        if link.color == Color::Red {
            assert!(!tree.red(link.left));
            assert!(!tree.red(link.right));
        }
        let left = walk(tree, link.left, Some(slot), seen, low, index);
        let right = walk(tree, link.right, Some(slot), seen, index + 1, high);
        assert_eq!(left, right);
        left + usize::from(link.color == Color::Black)
    }

    assert!(!tree.red(tree.root()));
    let mut seen = [false; 7];
    walk(tree, tree.root(), None, &mut seen, 0, 7);
    assert_eq!(&seen, live);
    let mut next = tree.first();
    for (index, _) in live.iter().enumerate().filter(|(_, exists)| **exists) {
        let node = next.expect("every retained key reachable");
        assert_eq!(node.index(), index);
        next = tree.successor(node);
    }
    assert!(next.is_none());
    assert_eq!(tree.is_empty(), live.iter().all(|&value| !value));
    assert_eq!(tree.first().map(Slot::index), live.iter().position(|&v| v));
}

#[test]
fn insertion_and_exact_removal_preserve_nodes_and_black_height() {
    // Exercise every insertion order and every cyclic order of removal.
    fn permutations(tree: &mut Tree, order: &mut [usize; 7], index: usize) {
        if index != order.len() {
            for next in index..order.len() {
                order.swap(index, next);
                permutations(tree, order, index + 1);
                order.swap(index, next);
            }
            return;
        }
        for offset in 0..order.len() {
            let mut live = [false; 7];
            for &key in order.iter() {
                let position = tree.prepare(|slot| key.cmp(&slot.index())).unwrap();
                tree.insert(Slot::new(key).unwrap(), position);
                live[key] = true;
                verify(tree, &live);
            }
            assert!(tree.prepare(|slot| 3usize.cmp(&slot.index())).is_err());
            for step in 0..order.len() {
                let key = order[(offset + step) % order.len()];
                tree.remove(Slot::new(key).unwrap());
                live[key] = false;
                verify(tree, &live);
            }
        }
    }
    let links = Box::leak(Box::new([Link::EMPTY; 7]));
    let mut tree = Tree::new(links);
    permutations(&mut tree, &mut [0, 1, 2, 3, 4, 5, 6], 0);
}

#[test]
fn sparse_ranges_exclude_intersections_and_reuse_only_exact_positions() {
    use super::lane::{Lane, Ranged, RegionStorage};
    use limen_treaty::model::{PageOffset, PageRange};

    struct Region(PageRange);
    impl Ranged for Region {
        type Coordinate = PageOffset;

        fn range(&self) -> PageRange {
            self.0
        }
    }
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
        let key = lane.records().next_key().unwrap();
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
    let successor = lane.records().next_key().unwrap();
    assert_eq!(keys[1].slot(), successor.slot());
    assert_ne!(keys[1], successor);
    assert!(lane.position(range(2, 7)).is_err());
    assert_eq!(lane.records().next_key(), Ok(successor));
    let replacement = range(2, 6);
    lane.publish(
        successor,
        lane.position(replacement).unwrap(),
        Region(replacement),
    );
    assert!(lane.records().get(keys[1]).is_none());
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
    use super::lane::{Lane, Ranged, RegionStorage};
    use limen_treaty::model::{PageOffset, PageRange};
    use std::panic::{AssertUnwindSafe, catch_unwind};

    struct Original(PageRange);
    impl Ranged for Original {
        type Coordinate = PageOffset;

        fn range(&self) -> PageRange {
            self.0
        }
    }
    let range = |end| PageRange::new(PageOffset::new(1), PageOffset::new(end)).unwrap();
    let storage = Box::leak(Box::new(RegionStorage::<Original, 1>::new()));
    let mut lane = Lane::new((), storage).unwrap();
    let key = lane.records().next_key().unwrap();
    let insertion = lane.position(range(3)).unwrap();
    let mismatch = catch_unwind(AssertUnwindSafe(|| {
        lane.publish(key, insertion, Original(range(4)))
    }));
    assert!(mismatch.is_err());
    assert!(lane.is_empty());
    assert_eq!(lane.records().next_key(), Ok(key));
    lane.publish(key, lane.position(range(3)).unwrap(), Original(range(3)));
    assert_eq!(lane.remove(key).0, range(3));
}

#[test]
fn ordered_records_follow_keys_after_removal_and_position_reuse() {
    use super::slots::OrderedSupply;

    let store = Box::leak(Box::new(OrderedSupply::<u32, 5>::new()));
    let mut ordered = store.indexed();
    let mut live = std::collections::BTreeSet::new();
    let keys = [5u32, 9, 1, 3, 7];
    for value in keys {
        let slot = ordered.records().vacant().unwrap();
        let insertion = ordered.prepare(|other| value.cmp(other)).unwrap();
        ordered.insert(slot, insertion, value);
        assert!(live.insert(value));
        assert!(ordered.prepare(|other| value.cmp(other)).is_err());
    }
    assert!(ordered.records().vacant().is_none());
    for (old, new) in keys.into_iter().zip([2u32, 10, 6, 8, 4]) {
        let slot = ordered.find(|x| old.cmp(x)).unwrap();
        assert_eq!(ordered.remove(slot), old);
        assert!(live.remove(&old));
        assert_eq!(ordered.records().vacant(), Some(slot));
        assert!(ordered.find(|x| old.cmp(x)).is_none());
        let insertion = ordered.prepare(|other| new.cmp(other)).unwrap();
        ordered.insert(slot, insertion, new);
        assert!(live.insert(new));
        assert_eq!(ordered.records().len(), live.len());
        assert_eq!(ordered.first(), live.first());
        for cursor in 0..=11 {
            let mut next = ordered.following(|x| *x <= cursor);
            for expected in live.range((cursor + 1)..) {
                let slot = next.unwrap();
                assert_eq!(&ordered.records()[slot], expected);
                next = ordered.successor(slot);
            }
            assert!(next.is_none());
        }
    }
    for value in live {
        let slot = ordered.find(|x| value.cmp(x)).unwrap();
        assert_eq!(ordered.remove(slot), value);
    }
    assert!(ordered.records().is_empty());
    assert!(ordered.tree().is_empty());
}

#[test]
fn independent_lanes_allow_containment_and_reuse_without_replacing_the_enclosing_record() {
    use super::lane::{Lane, Ranged, RegionStorage};
    use limen_treaty::model::{PageOffset, PageRange};

    struct Region(PageRange);
    impl Ranged for Region {
        type Coordinate = PageOffset;

        fn range(&self) -> PageRange {
            self.0
        }
    }

    let mut outer = Lane::new((), Box::leak(Box::new(RegionStorage::<Region, 1>::new()))).unwrap();
    let mut inner = Lane::new((), Box::leak(Box::new(RegionStorage::<Region, 2>::new()))).unwrap();
    let point = PageOffset::new;
    let range = |start, end| PageRange::new(point(start), point(end)).unwrap();
    let reserved = range(1, 8);
    let parent = outer.records().next_key().unwrap();
    outer.publish(parent, outer.position(reserved).unwrap(), Region(reserved));
    let [left, right] = [range(2, 5), range(5, 8)].map(|child| {
        assert_eq!(outer.conflict(child), Some(reserved));
        let key = inner.records().next_key().unwrap();
        inner.publish(key, inner.position(child).unwrap(), Region(child));
        key
    });
    assert!(inner.position(range(4, 6)).is_err());
    assert!(inner.containing(point(1)).is_none());
    assert_eq!(inner.remove(left).0, range(2, 5));
    let again = inner.records().next_key().unwrap();
    inner.publish(
        again,
        inner.position(range(2, 5)).unwrap(),
        Region(range(2, 5)),
    );
    assert!(inner.records().get(left).is_none());
    assert_eq!(inner.containing(point(2)).unwrap().0, again);
    assert_eq!(inner.containing(point(5)).unwrap().0, right);
    assert_eq!(outer.containing(point(5)).unwrap().0, parent);
    assert_eq!(outer.remove(parent).0, reserved);
    assert_eq!(inner.remove(right).0, range(5, 8));
    assert_eq!(inner.remove(again).0, range(2, 5));
}
