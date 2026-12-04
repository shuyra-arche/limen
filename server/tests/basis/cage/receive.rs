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

#[test]
fn closing_source_refuses_distribution_but_preserves_use_receipts_and_release() {
    use crate::basis::pend::{self, DeliveryMode, DirectSlot, RecordSlot};
    use crate::metal::sync::treaty::TurnWorkspace;

    let owner = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let peer = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let root = Box::leak(Box::new(DirectSlot::new()));
    let (grant, _) = peer.issue_bind(root, Slow).unwrap();
    let receive = owner.reserve().unwrap();
    let local = owner.delivery(receive).unwrap();
    let mut work = TurnWorkspace::<2>::new();
    let mut plan = work.plan();
    grant.plan(&mut plan).unwrap();
    local.plan(&mut plan);
    let handle = plan
        .acquire(Slow, |held| {
            local.deliver(held, grant, DeliveryMode::Share).unwrap()
        })
        .unwrap();

    // Discover an exact source and target before closure wins the commit race.
    let mut plan = work.plan();
    owner.reference().plan(&mut plan);
    let source = plan
        .acquire(Slow, |held| {
            owner
                .reference()
                .holding::<super::CageBind>(held, handle, None)
                .unwrap()
        })
        .unwrap();
    let reserved = peer.reserve().unwrap();
    let target = peer.delivery(reserved).unwrap();
    let child = Box::leak(Box::new(RecordSlot::new()));
    let mut work = TurnWorkspace::<4>::new();
    let mut plan = work.plan();
    source.plan(&mut plan).unwrap();
    target.plan(&mut plan);
    child.plan_publication(&mut plan);
    owner.begin_close().unwrap();
    plan.acquire(Slow, |held| {
        let permit = source.resolve(held).unwrap();
        assert!(permit.reference() == peer.reference());
        for mode in [DeliveryMode::Share, DeliveryMode::Transfer] {
            assert_eq!(
                target.deliver(held, source, mode),
                Err(Error::Pend(pend::Error::DistributionClosed))
            );
        }
        assert!(matches!(
            target.derive(held, source, child, permit),
            Err(Error::Pend(pend::Error::DistributionClosed))
        ));
        // The open direct source can still fill the same reservation and child record.
        target.derive(held, grant, child, permit).unwrap();
    })
    .unwrap();
    assert_eq!(owner.receipts().result(receive), Ok(Some(handle)));
    assert!(peer.receipts().result(reserved).unwrap().is_some());
    grant
        .with_borrow(Slow, |borrow| {
            assert_eq!(borrow.observe().unwrap().holdings, 2)
        })
        .unwrap();
    source.release().unwrap();
    grant
        .with_borrow(Slow, |borrow| {
            assert_eq!(borrow.observe().unwrap().holdings, 1)
        })
        .unwrap();
}
