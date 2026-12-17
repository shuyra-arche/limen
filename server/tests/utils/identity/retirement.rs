use super::super::{
    Entry, Generation, GenerationTable, Key, KeyError, Reclamation, Reservation, ReserveError,
    Slot, State,
};
use core::num::NonZeroU32;

pub(super) fn issued_generation<Scope>(key: Key<Scope>) -> u32 {
    key.generation.0.get()
}

impl<Scope: Copy + Eq, T> GenerationTable<'_, Scope, T> {
    /// Prepare a real free position for its last admission. Settlement and
    /// all generation checks still use the ordinary owner path.
    pub(crate) fn last_issue_at(&mut self, index: usize) {
        let entry = &mut self.entries[index];
        assert!(matches!(entry.state, State::Free { .. }));
        assert_eq!(entry.generation, None);
        entry.generation = Some(Generation(NonZeroU32::new(u32::MAX - 1).unwrap()));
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
