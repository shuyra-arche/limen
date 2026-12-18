use super::super::{
    Entry, Generation, GenerationTable, Key, KeyError, Reclamation, Reservation, ReserveError,
    Slot, State,
};
use core::num::NonZeroU32;

pub(super) fn issued_generation<Scope>(key: Key<Scope>) -> u32 {
    key.generation.0.get()
}

impl<Scope: Copy + Eq, Storage: super::super::Entries> super::super::Table<Scope, Storage> {
    /// Prepare a real free position for its last admission. Settlement and
    /// all generation checks still use the ordinary owner path.
    pub(crate) fn last_issue_at(&mut self, index: usize) {
        let (next, _) = self.free_entry(Slot::new(index).unwrap());
        let entry = self.entries.at_mut(index);
        assert!(matches!(entry.state, State::Free { .. }));
        assert_eq!(entry.generation, None);
        entry.state = State::Free { next };
        entry.generation = Some(Generation(NonZeroU32::new(u32::MAX - 1).unwrap()));
    }
}

impl<Scope: Copy + Eq, Storage: super::super::Entries<core::num::NonZeroU64>>
    super::super::Table<Scope, Storage, core::num::NonZeroU64>
{
    pub(crate) fn next_wide_issue(&mut self, index: usize, next: core::num::NonZeroU64) {
        let (successor, _) = self.free_entry(index);
        let entry = self.entries.at_mut(index);
        assert!(matches!(entry.state, State::Free { .. }));
        assert!(entry.generation.is_none_or(|issued| issued < next));
        entry.state = State::Free { next: successor };
        entry.generation = core::num::NonZeroU64::new(next.get() - 1);
    }
}

#[test]
fn maximum_generation_can_settle_while_the_rest_of_the_table_is_full() {
    let mut entries = [const { Entry::EMPTY }; 2];
    let mut table = GenerationTable::new((), &mut entries).unwrap();
    // Start two legitimate free slots immediately below their last issue.
    table.last_issue_at(0);
    table.last_issue_at(1);
    let first = table.reserve().unwrap();
    let second = table.reserve().unwrap();
    assert_eq!(first.key().generation.0.get(), u32::MAX);
    assert_eq!(second.key().generation.0.get(), u32::MAX);
    assert_eq!(table.reserve().unwrap_err(), ReserveError::Capacity);

    let published = table.publish(first, 8).unwrap();
    table.detach(published).unwrap();
    let (reclamation, original) = table.reclaim(published).unwrap();
    assert_eq!(original, 8);
    table.release(reclamation).unwrap();
    assert_eq!(table.reserve().unwrap_err(), ReserveError::Capacity);

    let reclamation = table.cancel(second).unwrap();
    table.release(reclamation).unwrap();
    assert_eq!(
        table.reserve().unwrap_err(),
        ReserveError::IdentityExhausted
    );
    assert_eq!(table.check_reserve(1), Err(ReserveError::IdentityExhausted));
    assert_eq!(table.check_reserve(0), Ok(()));
    assert!(
        table
            .entries
            .iter()
            .all(|entry| matches!(entry.state, State::Retired))
    );
}

#[test]
fn stale_and_outside_keys_cannot_change_the_current_entry() {
    let mut entries = [Entry::EMPTY];
    let mut table = GenerationTable::new((), &mut entries).unwrap();
    let first = table.reserve().unwrap();
    let old_key = first.key();
    let pending = table.cancel(first).unwrap();
    table.release(pending).unwrap();
    let second = table.reserve().unwrap();
    let second_key = table.publish(second, 9).unwrap();

    let outside = Key {
        slot: Slot(1),
        ..second_key
    };
    assert_eq!(table.detach(outside), Err(KeyError::OutsideTable));
    assert_eq!(table.get(outside), None);
    assert_eq!(table.detach(old_key), Err(KeyError::Stale));
    assert_eq!(table.get(old_key), None);
    // Inject a replayed internal token. Safe callers cannot construct this.
    let (late, reason) = table.release(Reclamation(old_key)).unwrap_err();
    assert_eq!(reason, KeyError::Stale);
    assert_eq!(late.key(), old_key);
    let (duplicate, value, reason) = table.publish(Reservation(second_key), 1).unwrap_err();
    assert_eq!(reason, KeyError::WrongState);
    assert_eq!(duplicate.key(), second_key);
    assert_eq!(value, 1);
    assert_eq!(table.get(second_key), Some(&9));
    table.detach(second_key).unwrap();
    let (actual, value) = table.reclaim(second_key).unwrap();
    assert_eq!(value, 9);
    table.release(actual).unwrap();
}

#[test]
fn occupancy_spans_private_reservation_detachment_and_final_release() {
    let mut entries = [const { Entry::EMPTY }; 2];
    let mut table = GenerationTable::new((), &mut entries).unwrap();
    table.last_issue_at(0);
    table.last_issue_at(1);
    assert!(table.is_empty());
    let reservation = table.reserve().unwrap();
    assert_eq!(table.occupied(), 1);
    let key = table.publish(reservation, 19).unwrap();
    table.detach(key).unwrap();
    assert_eq!(table.occupied(), 1);
    assert_eq!(table.remove_settled(key), Err(KeyError::WrongState));
    let (duty, _) = table.reclaim(key).unwrap();
    assert_eq!(table.occupied(), 1);
    table.release(duty).unwrap();
    assert!(table.is_empty());
    assert_eq!(table.check_reserve(2), Err(ReserveError::Capacity));
    assert_eq!(table.check_reserve(1), Ok(()));
    assert!(table.is_empty());

    let last = table.reserve().unwrap();
    let pending = table.cancel(last).unwrap();
    assert_eq!(table.occupied(), 1);
    assert_eq!(table.reserve().unwrap_err(), ReserveError::Capacity);
    table.release(pending).unwrap();
    assert!(table.is_empty());
    assert_eq!(table.check_reserve(1), Err(ReserveError::IdentityExhausted));
    assert_eq!(
        table.release(Reclamation(key)).unwrap_err().1,
        KeyError::WrongState
    );
    assert!(table.is_empty());
}

#[test]
fn changed_preflight_cannot_consume_the_next_free_position() {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    let mut entries = [const { Entry::EMPTY }; 2];
    let mut table = GenerationTable::new(7, &mut entries).unwrap();
    let first = table.next_key().unwrap();
    table.publish_next(first, 12);
    let second = table.next_key().unwrap();
    assert_eq!(table.remove_settled(first), Ok(12));
    let current = table.next_key().unwrap();
    assert_eq!(current.slot(), first.slot());
    assert_ne!(first, current);

    for wrong in [first, second, current.local().in_scope(8)] {
        assert!(catch_unwind(AssertUnwindSafe(|| table.publish_next(wrong, 47))).is_err());
        assert_eq!(table.next_key(), Ok(current));
        assert_eq!(table.occupied(), 0);
        assert!(table.get(wrong).is_none());
    }
    table.publish_next(current, 30);
    assert_eq!(table.next_key(), Ok(second));
    table.publish_next(second, 40);
    assert_eq!(table.remove_settled(current), Ok(30));
    assert_eq!(table.remove_settled(second), Ok(40));
}

#[test]
fn inline_and_supplied_positions_have_the_same_order_and_last_release() {
    use super::super::InlineTable;

    let mut storage = [const { Entry::EMPTY }; 3];
    let mut external = GenerationTable::new((), &mut storage).unwrap();
    let mut resident = InlineTable::<u32, 3>::inline();
    for index in [0, 2] {
        external.last_issue_at(index);
        resident.last_issue_at(index);
    }
    let mut keys = [None; 3];
    for (index, position) in keys.iter_mut().enumerate() {
        let key = external.next_key().unwrap();
        assert_eq!(resident.next_key(), Ok(key));
        let value = index as u32;
        external.publish_next(key, value);
        resident.publish_next(key, value);
        *position = Some(key);
    }
    assert_eq!(external.next_key(), Err(ReserveError::Capacity));
    assert_eq!(resident.next_key(), external.next_key());
    for index in [1, 2, 0] {
        let key = keys[index].unwrap();
        assert_eq!(external.remove_settled(key), Ok(index as u32));
        assert_eq!(resident.remove_settled(key), Ok(index as u32));
        assert_eq!(external.occupied(), resident.occupied());
        assert_eq!(resident.get(key), None);
        assert_eq!(resident.next_key(), external.next_key());
    }
    let survivor = resident.next_key().unwrap();
    assert_eq!(survivor.slot(), Slot::new(1).unwrap());
    assert_ne!(Some(survivor), keys[1]);
    // Cancellation retains the same position until the returned duty settles.
    let hold = resident.reserve().unwrap();
    let duty = resident.cancel(hold).unwrap();
    assert_eq!(resident.next_key(), Err(ReserveError::Capacity));
    assert_eq!(resident.occupied(), 1);
    resident.release(duty).unwrap();
    assert!(resident.is_empty());
    assert_ne!(resident.next_key().unwrap(), survivor);
}

#[test]
fn both_widths_follow_actual_returns_before_the_untouched_suffix() {
    use super::super::InlineTable;
    use core::num::NonZeroU64;

    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let mut compact = InlineTable::<usize, 5>::inline();
        let mut wide = InlineTable::<usize, 5, NonZeroU64>::inline();
        let mut first = [None; 3];
        for (index, pair) in first.iter_mut().enumerate() {
            let a = compact.next_key().unwrap();
            let b = wide.next_key().unwrap();
            assert_eq!(a.slot().index(), index);
            assert_eq!(b.slot(), index);
            assert!(!compact.issued_at(index) && !wide.issued_at(index));
            compact.publish_next(a, index);
            wide.publish_next(b, index);
            *pair = Some((a, b));
        }
        for index in order {
            let (a, b) = first[index].unwrap();
            assert_eq!(compact.remove_settled(a), Ok(index));
            assert_eq!(wide.remove_settled(b), Ok(index));
            assert!(compact.issued_at(index) && wide.issued_at(index));
        }
        compact.check_reserve(5).unwrap();
        wide.check_reserve(5).unwrap();
        for index in order.into_iter().rev().chain(3..5) {
            let a = compact.next_key().unwrap();
            let b = wide.next_key().unwrap();
            assert_eq!(a.slot().index(), index);
            assert_eq!(b.slot(), index);
            assert_eq!(NonZeroU64::from(a.generation()), b.generation());
            assert_eq!(b.generation().get(), if index < 3 { 2 } else { 1 });
            compact.publish_next(a, index);
            wide.publish_next(b, index);
        }
        for (a, b) in first.into_iter().flatten() {
            assert!(compact.get(a).is_none() && wide.get(b).is_none());
        }
        assert_eq!(compact.next_key(), Err(ReserveError::Capacity));
        assert_eq!(wide.next_key(), Err(ReserveError::Capacity));
        assert!(!compact.issued_at(5) && !wide.issued_at(5));
    }
}

#[test]
fn only_the_wide_position_may_reissue_after_the_last_compact_generation() {
    use super::super::InlineTable;
    use core::num::NonZeroU64;
    let mut compact = InlineTable::<(), 1>::inline();
    let mut wide = InlineTable::<(), 1, NonZeroU64>::inline();
    compact.last_issue_at(0);
    wide.next_wide_issue(0, NonZeroU32::MAX.into());
    let a = compact.reserve().unwrap();
    let b = wide.reserve().unwrap();
    let stale = b.key();
    assert_eq!(NonZeroU64::from(a.key().generation()), stale.generation());
    let left = compact.cancel(a).unwrap();
    let right = wide.cancel(b).unwrap();
    compact.release(left).unwrap();
    wide.release(right).unwrap();
    assert_eq!(compact.next_key(), Err(ReserveError::IdentityExhausted));
    let next = wide.next_key().unwrap();
    assert_eq!(next.generation().get(), 1_u64 << 32);
    wide.publish_next(next, ());
    assert_eq!(wide.get(stale), None);
    assert_eq!(wide.remove_settled(next), Ok(()));
    wide.next_wide_issue(0, NonZeroU64::MAX);
    let last = wide.next_key().unwrap();
    wide.publish_next(last, ());
    wide.detach(last).unwrap();
    assert_eq!(wide.published_at_mut(0), None);
    assert_eq!(wide.next_key(), Err(ReserveError::Capacity));
    let (duty, ()) = wide.reclaim(last).unwrap();
    assert_eq!(wide.next_key(), Err(ReserveError::Capacity));
    wide.release(duty).unwrap();
    assert_eq!(wide.next_key(), Err(ReserveError::IdentityExhausted));
    assert!(wide.issued_at(0) && wide.is_empty());
}
