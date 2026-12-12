use super::{DeadlineId, Deadlines, Failure, Slot};
use core::num::NonZeroU64;

#[test]
fn due_members_do_not_hold_the_scheduled_minimum_or_block_each_other() {
    let mut deadlines = Deadlines::<_, 4>::new();
    let later = deadlines.arm(1, 30).unwrap();
    let first = deadlines.arm(2, 10).unwrap();
    let second = deadlines.arm(3, 10).unwrap();
    let next = deadlines.arm(4, 20).unwrap();
    assert_eq!(deadlines.earliest(), Some(10));
    assert_eq!(deadlines.discover_due(9, 4), 0);
    assert_eq!(deadlines.discover_due(10, 1), 1);
    assert_eq!(deadlines.earliest(), Some(10));
    assert_eq!(deadlines.due(), Some((first, 2, 10)));
    assert_eq!(deadlines.discover_due(20, 2), 2);
    assert_eq!(deadlines.earliest(), Some(30));

    deadlines.rotate_due(first, 2).unwrap();
    assert_eq!(deadlines.due(), Some((second, 3, 10)));
    assert_eq!(deadlines.retire_due(next, 9), Err(Failure::Gone));
    assert_eq!(deadlines.retire_due(later, 1), Err(Failure::NotDue));
    deadlines.retire_due(second, 3).unwrap();
    assert_eq!(deadlines.due(), Some((next, 4, 20)));
    deadlines.retire_due(next, 4).unwrap();
    assert_eq!(deadlines.due(), Some((first, 2, 10)));
    deadlines.retire_due(first, 2).unwrap();
    assert_eq!(deadlines.due(), None);
}

#[test]
fn exact_cancellation_repairs_the_heap_and_reuse_rejects_old_tock() {
    let mut deadlines = Deadlines::<_, 5>::new();
    let first = deadlines.arm(1, 10).unwrap();
    let high = deadlines.arm(2, 70).unwrap();
    let middle = deadlines.arm(3, 40).unwrap();
    let next = deadlines.arm(4, 20).unwrap();
    let following = deadlines.arm(5, 25).unwrap();
    assert_eq!(deadlines.arm(6, 15), Err(Failure::Capacity));
    assert_eq!(deadlines.unarm(next, 1), Err(Failure::Gone));
    deadlines.unarm(next, 4).unwrap();
    deadlines.unarm(first, 1).unwrap();
    deadlines.unarm(middle, 3).unwrap();
    assert_eq!(deadlines.earliest(), Some(25));
    let replacement = deadlines.arm(6, 15).unwrap();
    assert_eq!(replacement.slot, middle.slot);
    assert_ne!(replacement, middle);
    assert_eq!(deadlines.discover_due(100, 5), 3);
    assert_eq!(deadlines.unarm(replacement, 6), Err(Failure::AlreadyDue));
    assert_eq!(deadlines.check_due(middle, 6), Err(Failure::Gone));
    for (tock, occupancy, deadline) in [(replacement, 6, 15), (following, 5, 25), (high, 2, 70)] {
        assert_eq!(deadlines.due(), Some((tock, occupancy, deadline)));
        deadlines.retire_due(tock, occupancy).unwrap();
    }
    assert_eq!(deadlines.earliest(), None);
    assert_eq!(deadlines.due(), None);
}

#[test]
fn refused_deadline_keeps_due_work_and_releases_only_its_own_slot() {
    let mut deadlines = Deadlines::<_, 3>::new();
    let due = deadlines.reserve(1, 10).unwrap().commit();
    let later = deadlines.reserve(2, 40).unwrap().commit();
    assert_eq!(deadlines.discover_due(10, 1), 1);

    let refused = {
        let pending = deadlines.reserve(3, 20).unwrap();
        pending.id()
    };
    assert_eq!(deadlines.earliest(), Some(40));
    assert_eq!(deadlines.due(), Some((due, 1, 10)));
    let next = deadlines.reserve(3, 30).unwrap().commit();
    assert_eq!(next.slot, refused.slot);
    assert_ne!(next, refused);
    assert_eq!(deadlines.withdraw(refused, 3), Err(Failure::Gone));
    assert_eq!(deadlines.discover_due(40, 3), 2);
    for (id, target, count) in [(due, 1, 10), (next, 3, 30), (later, 2, 40)] {
        assert_eq!(deadlines.due(), Some((id, target, count)));
        deadlines.retire_due(id, target).unwrap();
    }
    assert_eq!(deadlines.due(), None);
}

#[test]
fn rollback_retires_the_last_generation() {
    let mut deadlines = Deadlines::<_, 1>::new();
    deadlines.slots[0] = Slot::Vacant {
        generation: NonZeroU64::MAX,
        next: None,
    };
    drop(deadlines.reserve(1, 20).unwrap());
    assert_eq!(deadlines.earliest(), None);
    assert!(matches!(
        deadlines.reserve(1, 30),
        Err(Failure::IdentityExhausted)
    ));
}

#[test]
fn an_exhausted_generation_cannot_be_reissued() {
    let mut deadlines = Deadlines::<_, 1>::new();
    deadlines.slots[0] = Slot::Vacant {
        generation: NonZeroU64::MAX,
        next: None,
    };
    let original = deadlines.arm(1, 20).unwrap();
    assert_eq!(
        original,
        DeadlineId {
            owner: core::ptr::from_ref(&deadlines).addr(),
            slot: 0,
            generation: NonZeroU64::MAX,
        }
    );
    assert_eq!(deadlines.discover_due(20, 1), 1);
    deadlines.retire_due(original, 1).unwrap();
    assert_eq!(deadlines.check_capacity(), Err(Failure::IdentityExhausted));
    assert_eq!(deadlines.arm(2, 40), Err(Failure::IdentityExhausted));
    assert_eq!(deadlines.check_due(original, 1), Err(Failure::Gone));
}

#[test]
fn due_work_keeps_capacity_until_the_exact_registration_is_withdrawn() {
    let mut deadlines = Deadlines::<_, 1>::new();
    let original = deadlines.arm(7, 11).unwrap();
    assert_eq!(deadlines.withdraw(original, 8), Err(Failure::Gone));
    assert_eq!(deadlines.earliest(), Some(11));
    assert_eq!(deadlines.arm(8, 12), Err(Failure::Capacity));

    assert_eq!(deadlines.discover_due(11, 1), 1);
    assert_eq!(deadlines.earliest(), None);
    assert_eq!(deadlines.due(), Some((original, 7, 11)));
    assert_eq!(deadlines.arm(8, 12), Err(Failure::Capacity));
    for _ in 0..3 {
        deadlines.rotate_due(original, 7).unwrap();
        assert_eq!(deadlines.due(), Some((original, 7, 11)));
        assert_eq!(deadlines.withdraw(original, 8), Err(Failure::Gone));
        assert_eq!(deadlines.arm(8, 12), Err(Failure::Capacity));
    }

    deadlines.withdraw(original, 7).unwrap();
    assert_eq!(deadlines.due(), None);
    let replacement = deadlines.arm(7, 19).unwrap();
    assert_ne!(original, replacement);
    assert_eq!(deadlines.withdraw(original, 7), Err(Failure::Gone));
    assert_eq!(deadlines.earliest(), Some(19));
    assert_eq!(deadlines.discover_due(18, 1), 0);
    assert_eq!(deadlines.discover_due(19, 1), 1);
    assert_eq!(deadlines.retire_due(original, 7), Err(Failure::Gone));
    assert_eq!(deadlines.due(), Some((replacement, 7, 19)));
    deadlines.withdraw(replacement, 7).unwrap();
    assert_eq!(deadlines.withdraw(replacement, 7), Err(Failure::Gone));
    assert_eq!(deadlines.due(), None);
}

#[test]
fn withdrawal_before_or_after_discovery_preserves_other_deadlines() {
    // Exercise every cancellation set on several insertion orders. Expected
    // expiry is derived from the original deadlines, independently of storage
    // slots, heap positions and Due links.
    for order in [
        [0, 1, 2, 3, 4],
        [4, 3, 2, 1, 0],
        [0, 4, 2, 1, 3],
        [3, 1, 4, 0, 2],
    ] {
        for cancelled in 0..32 {
            for discovered in [false, true] {
                let mut deadlines = Deadlines::<_, 5>::new();
                let originals = order.map(|target| {
                    let deadline = 10 + target * 7;
                    (deadlines.arm(target, deadline).unwrap(), target, deadline)
                });
                if discovered {
                    assert_eq!(deadlines.discover_due(100, 5), 5);
                }
                for &(id, target, _) in &originals {
                    if cancelled & (1 << target) != 0 {
                        deadlines.withdraw(id, target).unwrap();
                        assert_eq!(deadlines.withdraw(id, target), Err(Failure::Gone));
                    }
                }
                for target in 0..5 {
                    if cancelled & (1 << target) != 0 {
                        continue;
                    }
                    let &(id, _, deadline) = originals
                        .iter()
                        .find(|(_, original, _)| *original == target)
                        .unwrap();
                    if !discovered {
                        assert_eq!(deadlines.earliest(), Some(deadline));
                        assert_eq!(deadlines.discover_due(deadline - 1, 1), 0);
                        assert_eq!(deadlines.discover_due(deadline, 1), 1);
                    }
                    assert_eq!(deadlines.due(), Some((id, target, deadline)));
                    deadlines.retire_due(id, target).unwrap();
                }
                assert_eq!(deadlines.earliest(), None);
                assert_eq!(deadlines.due(), None);
                // All actual registrations are now gone, including cancelled
                // ones. Exactly the full original capacity is available.
                for target in 0..5 {
                    deadlines.arm(target, 200).unwrap();
                }
                assert_eq!(deadlines.arm(5, 200), Err(Failure::Capacity));
            }
        }
    }
}

#[test]
fn cancellation_does_not_reuse_an_exhausted_scheduled_or_due_identity() {
    for discovered in [false, true] {
        let mut deadlines = Deadlines::<_, 1>::new();
        deadlines.slots[0] = Slot::Vacant {
            generation: NonZeroU64::MAX,
            next: None,
        };
        let original = deadlines.arm(7, 11).unwrap();
        if discovered {
            assert_eq!(deadlines.discover_due(11, 1), 1);
        }
        deadlines.withdraw(original, 7).unwrap();
        assert_eq!(deadlines.withdraw(original, 7), Err(Failure::Gone));
        assert_eq!(deadlines.earliest(), None);
        assert_eq!(deadlines.due(), None);
        assert_eq!(deadlines.arm(7, 11), Err(Failure::IdentityExhausted));
    }
}

#[test]
fn equal_local_deadline_positions_do_not_cross_clock_owners() {
    let mut first = Deadlines::<_, 1>::new();
    let mut peer = Deadlines::<_, 1>::new();
    let original = first.arm(7, 10).unwrap();
    let other = peer.arm(7, 10).unwrap();
    assert_ne!(original, other);
    assert_eq!(peer.withdraw(original, 7), Err(Failure::Gone));
    assert_eq!(first.discover_due(10, 1), 1);
    assert_eq!(peer.discover_due(10, 1), 1);
    assert_eq!(first.retire_due(other, 7), Err(Failure::Gone));
    first.retire_due(original, 7).unwrap();
    peer.retire_due(other, 7).unwrap();
}

#[test]
fn empty_and_partially_retired_supplies_distinguish_capacity() {
    let mut empty = Deadlines::<u8, 0>::new();
    assert_eq!(empty.arm(1, 10), Err(Failure::Capacity));

    let mut deadlines = Deadlines::<_, 2>::new();
    deadlines.slots[0] = Slot::Vacant {
        generation: NonZeroU64::MAX,
        next: None,
    };
    let last = deadlines.arm(1, 10).unwrap();
    let live = deadlines.arm(2, 20).unwrap();
    assert_eq!(deadlines.check_capacity(), Err(Failure::Capacity));
    deadlines.unarm(last, 1).unwrap();
    assert_eq!(deadlines.check_capacity(), Err(Failure::Capacity));
    deadlines.discover_due(20, 1);
    assert_eq!(deadlines.check_capacity(), Err(Failure::Capacity));
    deadlines.retire_due(live, 2).unwrap();
    assert_eq!(deadlines.check_capacity(), Ok(()));
    let replacement = deadlines.arm(3, 30).unwrap();
    assert_eq!(replacement.slot, live.slot);
    assert_ne!(replacement, live);
}
