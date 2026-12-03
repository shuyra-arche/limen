use super::{CageStorage, Cancel, CloseProgress, Error, LocalReceive};
use crate::metal::sync::treaty::TurnMode::Slow;
use std::boxed::Box;

#[test]
fn receive_group_capacity_failure_preserves_each_available_position() {
    let storage = Box::leak(Box::new(CageStorage::new()));
    let owner = storage.create().unwrap();
    let grant = owner.reserve().unwrap();
    assert_eq!(owner.reserve_initial(0), Err(Error::Capacity));
    assert_eq!(owner.reserve_initial(4), Err(Error::Capacity));

    let group = owner.reserve_initial(3).unwrap();
    let receipts = owner.receipts();
    assert_eq!(receipts.result(grant), Ok(None));
    assert_eq!(
        receipts.result(LocalReceive::from(group)),
        Err(Error::TypeMismatch)
    );
    assert_eq!(receipts.initial_result(group), Ok(None));
    assert_eq!(receipts.cancel(group), Ok(Cancel::Cancelled));
    assert_eq!(receipts.cancel(group), Ok(Cancel::Cancelled));
    assert_eq!(receipts.initial_result(group), Err(Error::Cancelled));
    receipts.forget(group).unwrap();

    let replacement = owner.reserve_initial(3).unwrap();
    assert_eq!(receipts.cancel(group), Err(Error::StaleReceive));
    assert_eq!(receipts.initial_result(replacement), Ok(None));
    receipts.cancel(grant).unwrap();
    receipts.forget(grant).unwrap();
    receipts.cancel(replacement).unwrap();
    receipts.forget(replacement).unwrap();
}

#[test]
fn close_returns_all_unpublished_group_positions_in_one_step() {
    let storage = Box::leak(Box::new(CageStorage::new()));
    let owner = storage.create().unwrap();
    let group = owner.reserve_initial(4).unwrap();
    owner.begin_close().unwrap();
    assert_eq!(owner.advance_close(Slow), Ok(CloseProgress::Pending));
    let receipts = owner.receipts();
    assert_eq!(receipts.initial_result(group), Err(Error::Cancelled));
    receipts.forget(group).unwrap();

    for _ in 0..12 {
        if owner.advance_close(Slow).unwrap() == CloseProgress::Retired {
            let next = storage.create().unwrap();
            assert_eq!(
                next.receipts().initial_result(group),
                Err(Error::StaleReceive)
            );
            assert!(next.reserve_initial(4).is_ok());
            return;
        }
    }
    panic!("the Cage did not retire after the original receipt was forgotten");
}
