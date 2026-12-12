use super::*;

type TestSlot = Slot<u8, u8, u8, u8>;

#[test]
fn replay_precedes_closure_and_never_consumes_the_next_sequence() {
    let mut slot = TestSlot::EMPTY;
    assert_eq!(slot.publish(0, true, 1, 2), Err(History::InvalidSequence));
    assert_eq!(slot.publish(2, true, 1, 2), Err(History::InvalidSequence));
    slot.publish(1, true, 7, 3).unwrap();
    assert_eq!(slot.publish(1, false, 8, 4), Err(History::AlreadyPublished));
    assert_eq!(slot.publish(2, false, 8, 4), Err(History::Closed));
    assert_eq!(slot.publish(2, true, 8, 4), Err(History::SlotOccupied));
    assert_eq!(slot.pending(), Some((1, 7)));
    assert_eq!(slot.initial, Some(3));
    assert_eq!(slot.forget(1), Err(History::DecisionPending));
    slot.accept((1, 7), 9);
    assert_eq!(slot.forget(1), Err(History::DecisionPending));
    assert!(!slot.caller_withdrawn());
    assert_eq!(slot.obligation(), Some(9));
    slot.settle(9, Decision::Done);
    slot.finish_return(Return::Initial);
    assert_eq!(slot.check_next(2, true), Err(History::SlotOccupied));
    slot.forget(1).unwrap();
    assert_eq!(slot.check_next(1, false), Err(History::Expired));
    slot.publish(2, true, 8, 4).unwrap();
    assert_eq!(slot.pending(), Some((2, 8)));
    assert_eq!(slot.forget(1), Err(History::Expired));
}

#[test]
fn final_sequence_can_be_forgotten_and_never_wraps() {
    // Start at the boundary without iterating over all earlier publications.
    let mut slot = TestSlot {
        watermark: u64::MAX - 1,
        ..TestSlot::EMPTY
    };
    slot.publish(u64::MAX, true, 7, 3).unwrap();
    slot.resolve((u64::MAX, 7), Decision::Word(9));
    slot.finish_return(Return::Initial);
    slot.forget(u64::MAX).unwrap();
    assert_eq!(slot.check_next(u64::MAX, true), Err(History::Expired));
    assert_eq!(slot.check_next(0, true), Err(History::InvalidSequence));
}

#[test]
fn forget_requires_both_original_returns_to_settle_in_either_order() {
    for observer_first in [true, false] {
        let mut slot = TestSlot::EMPTY;
        slot.publish(1, true, 7, 3).unwrap();
        slot.reserve_observation(1).unwrap().publish(8);
        assert!(matches!(
            slot.reserve_observation(1),
            Err(History::ObserverCapacity)
        ));
        slot.resolve((1, 7), Decision::Word(23));
        assert!(matches!(
            slot.reserve_observation(1),
            Err(History::AlreadyResolved)
        ));
        slot.forget(1).unwrap();
        assert!(matches!(slot.reserve_observation(1), Err(History::Expired)));
        assert_eq!(slot.check_next(1, true), Err(History::Expired));
        assert_eq!(slot.check_next(2, true), Err(History::SlotOccupied));
        let (first, last) = if observer_first {
            (Return::Observer, Return::Initial)
        } else {
            (Return::Initial, Return::Observer)
        };
        slot.finish_return(first);
        assert!(matches!(
            slot.current,
            Record::Returning(Decision::Word(23))
        ));
        assert_eq!(slot.check_next(2, true), Err(History::SlotOccupied));
        slot.finish_return(last);
        slot.publish(2, true, 8, 4).unwrap();
        assert_eq!(slot.observer, None);
    }
}

#[test]
fn withdrawal_leaves_the_admitted_operation_and_observer_intact() {
    let mut slot = TestSlot::EMPTY;
    slot.publish(1, true, 7, 3).unwrap();
    slot.accept((1, 7), 9);
    assert!(!slot.caller_withdrawn());
    slot.reserve_observation(1).unwrap().publish(8);
    slot.finish_return(Return::Initial);
    assert!(slot.caller_withdrawn());
    assert_eq!(slot.obligation(), Some(9));
    assert_eq!(slot.observer, Some(8));
    slot.settle(9, Decision::Rejected(Rejection::Closed));
    assert!(!slot.caller_withdrawn());
    slot.finish_return(Return::Observer);
    assert!(matches!(
        slot.present(1),
        Ok(Observed::Resolved(Decision::Rejected(Rejection::Closed)))
    ));
    slot.forget(1).unwrap();
    assert_eq!(slot.check_next(2, true), Ok(()));
}

#[test]
fn only_an_unresolved_original_can_signal_withdrawal() {
    let mut slot = TestSlot::EMPTY;
    assert!(!slot.caller_withdrawn());
    slot.publish(1, true, 7, 3).unwrap();
    slot.reserve_observation(1).unwrap().publish(8);
    slot.finish_return(Return::Observer);
    assert!(!slot.caller_withdrawn());
    slot.finish_return(Return::Initial);
    assert!(slot.caller_withdrawn());
    assert_eq!(slot.pending(), Some((1, 7)));
    slot.resolve((1, 7), Decision::Done);
    assert!(!slot.caller_withdrawn());
    slot.forget(1).unwrap();

    slot.publish(2, true, 8, 4).unwrap();
    slot.reserve_observation(2).unwrap().publish(9);
    slot.resolve((2, 8), Decision::Done);
    slot.finish_return(Return::Initial);
    slot.forget(2).unwrap();
    assert!(!slot.caller_withdrawn());
    slot.finish_return(Return::Observer);
    assert!(!slot.caller_withdrawn());
}

#[test]
fn observing_the_successor_never_reserves_it_or_its_return() {
    let mut slot = TestSlot::EMPTY;
    assert!(matches!(slot.observe(0), Err(History::InvalidSequence)));
    assert!(matches!(slot.observe(2), Err(History::InvalidSequence)));
    assert!(matches!(slot.observe(1), Ok(Observed::Unpublished)));
    assert_eq!(slot.forget(1), Err(History::InvalidSequence));
    assert!(matches!(
        slot.reserve_observation(1),
        Err(History::InvalidSequence)
    ));
    slot.publish(1, true, 7, 3).unwrap();
    assert!(matches!(slot.observe(1), Ok(Observed::Received)));
    slot.resolve((1, 7), Decision::Done);
    slot.forget(1).unwrap();
    assert!(matches!(slot.observe(1), Err(History::Expired)));
    assert!(matches!(slot.observe(2), Ok(Observed::Unpublished)));
    assert_eq!(slot.publish(2, true, 8, 4), Err(History::SlotOccupied));
    slot.finish_return(Return::Initial);
    slot.publish(2, true, 8, 4).unwrap();
    assert_eq!(slot.observer, None);
}

#[test]
fn provider_distinguishes_capacity_from_contention_and_revocation() {
    use crate::{
        basis::{cage, pend},
        units::request::{reject_cage, reject_pend},
        utils::sync::treaty::TurnAcquireError,
    };
    assert!(matches!(
        reject_cage(cage::Error::Capacity),
        Rejection::Capacity
    ));
    assert!(matches!(
        reject_cage(cage::Error::Pend(pend::Error::Capacity)),
        Rejection::Capacity
    ));
    assert!(matches!(
        reject_pend(pend::Error::Acquire(TurnAcquireError::Busy)),
        Rejection::Busy
    ));
    assert!(matches!(
        reject_pend(pend::Error::Revoked),
        Rejection::Denied
    ));
    assert!(matches!(
        reject_pend(pend::Error::Exhausted),
        Rejection::Stale
    ));
}
