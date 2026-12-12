use super::*;

#[test]
fn replay_precedes_closure_and_never_consumes_the_next_sequence() {
    let mut slot = Slot::<u8, u8>::EMPTY;
    assert_eq!(slot.check_next(0, true), Err(History::InvalidSequence));
    assert_eq!(slot.check_next(2, true), Err(History::InvalidSequence));
    assert_eq!(slot.check_next(1, true), Ok(()));
    slot.watermark = 1;
    slot.current = Record::Retained(Entry::Received(7));
    assert_eq!(slot.check_next(1, false), Err(History::AlreadyPublished));
    assert_eq!(slot.check_next(2, false), Err(History::Closed));
    assert_eq!(slot.check_next(2, true), Err(History::Busy));
    assert_eq!(slot.forget(1), Err(History::Busy));
    slot.current = Record::Retained(Entry::Admitted(9));
    assert_eq!(slot.forget(1), Err(History::Busy));
    slot.current = Record::Retained(Entry::Resolved(Decision::Done));
    slot.forget(1).unwrap();
    assert_eq!(slot.check_next(1, false), Err(History::Expired));
    assert_eq!(slot.check_next(2, true), Ok(()));
}

#[test]
fn final_sequence_can_be_forgotten_and_never_wraps() {
    let mut slot = Slot::<(), ()>::EMPTY;
    slot.watermark = u64::MAX;
    slot.current = Record::Retained(Entry::Resolved(Decision::Word(9)));
    slot.forget(u64::MAX).unwrap();
    assert_eq!(slot.check_next(u64::MAX, true), Err(History::Expired));
    assert_eq!(slot.check_next(0, true), Err(History::InvalidSequence));
}

#[test]
fn a_forgotten_result_blocks_reuse_until_return_settlement() {
    let mut slot = Slot::<(), ()>::EMPTY;
    slot.watermark = 4;
    slot.current = Record::Returning(Decision::Done);
    assert_eq!(slot.check_next(4, true), Err(History::Expired));
    assert_eq!(slot.check_next(5, true), Err(History::Busy));
    slot.retire_forgotten();
    assert_eq!(slot.check_next(5, true), Ok(()));
}
