use super::{Error, Generation, Prepaid, Use};
use core::{cell::Cell, num::NonZeroU64};

#[test]
fn cancellation_blocks_reuse_until_the_last_waiter_returns() {
    let mut slot = Prepaid::<u32, u32>::EMPTY;
    let first = slot.preflight().unwrap();
    slot.publish(first, 3);
    slot.retain_reader(first).unwrap();
    slot.retain_reader(first).unwrap();
    slot.cancel(first);
    assert_eq!(slot.observed(first), Err(Error::Gone));
    assert_eq!(slot.retain_reader(first), Err(Error::Gone));
    slot.release_reader(first);
    assert_eq!(slot.preflight(), Err(Error::Conflict));
    slot.release_reader(first);

    let next = slot.preflight().unwrap();
    assert_ne!(next, first);
    slot.publish(next, 9);
    assert_eq!(slot.retain_reader(first), Err(Error::Gone));
    assert_eq!(slot.observed(next), Ok(false));
    slot.cancel(next);
    assert!(slot.preflight().is_ok());
}

#[test]
fn only_a_readable_result_survives_settlement_and_waiters_block_acknowledgement() {
    struct Work<'a>(&'a Cell<bool>);
    impl Drop for Work<'_> {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }

    let released = Cell::new(false);
    let mut slot = Prepaid::EMPTY;
    let previous = NonZeroU64::new(u64::from(u32::MAX) - 1).unwrap();
    slot.generation = Some(Generation::try_from(previous).unwrap());
    let last = slot.preflight().unwrap();
    assert_eq!(last, Generation::LAST);
    slot.publish(last, Work(&released));
    slot.retain_reader(last).unwrap();
    assert!(!released.get());
    slot.resolve(last, 5);
    assert!(released.get());
    slot.retain_reader(last).unwrap();
    slot.release_reader(last);
    assert_eq!(slot.acknowledge(last), Err(Error::Conflict));
    assert!(matches!(slot.read(last), Some(Use::Ready(5))));
    slot.release_reader(last);
    assert_eq!(slot.observed(last), Ok(true));
    slot.acknowledge(last).unwrap();
    assert_eq!(slot.observed(last), Err(Error::Gone));
    assert_eq!(slot.preflight(), Err(Error::Exhausted));
}

#[test]
fn exhausted_observers_leave_work_and_the_prior_count_intact() {
    let mut slot = Prepaid::<u32, ()>::EMPTY;
    let first = slot.preflight().unwrap();
    slot.publish(first, 13);
    slot.audience = usize::MAX;
    assert_eq!(slot.retain_reader(first), Err(Error::Capacity));
    assert_eq!(slot.audience, usize::MAX);
    assert!(matches!(slot.read(first), Some(Use::Pending(13))));
}
