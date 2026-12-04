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
    let home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let published = home
        .publish_cage(
            Box::leak(Box::new(CageStorage::new())),
            Box::leak(Box::new(super::ObjectSlot::new())),
            Slow,
        )
        .unwrap();
    let (grant, _) = published.issue_bind(root, Slow).unwrap();
    let receive = owner.reserve().unwrap();
    let local = owner.delivery(receive).unwrap();
    let mut work = TurnWorkspace::<3>::new();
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
    let mut work = TurnWorkspace::<5>::new();
    let mut plan = work.plan();
    source.plan(&mut plan).unwrap();
    target.plan(&mut plan);
    child.plan_publication(&mut plan);
    owner.begin_close().unwrap();
    let subject = published.reference().unwrap();
    plan.acquire(Slow, |held| {
        let permit = source.resolve(held).unwrap();
        assert!(permit.reference() == subject);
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

#[test]
fn closing_the_publisher_seals_external_descendants_and_returns_custody_before_reclaim() {
    use crate::basis::pend::{self, DeliveryMode, DirectSlot};
    use crate::metal::sync::treaty::TurnWorkspace;

    let storage = Box::leak(Box::new(CageStorage::new()));
    let slot = Box::leak(Box::new(super::ObjectSlot::new()));
    let home = storage.create().unwrap();
    let child_storage = Box::leak(Box::new(CageStorage::new()));
    let published = home.publish_cage(child_storage, slot, Slow).unwrap();
    let subject = published.reference().unwrap();
    let root_slot = Box::leak(Box::new(DirectSlot::new()));
    let leaf_slot = Box::leak(Box::new(DirectSlot::new()));
    let (root, _) = published.issue_bind(root_slot, Slow).unwrap();
    let (leaf, _) = subject.derive_bind(root, leaf_slot, Slow).unwrap();
    let unused = Box::leak(Box::new(DirectSlot::new()));
    let receiver = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let receive = receiver.reserve().unwrap();
    let target = receiver.delivery(receive).unwrap();

    let mut work = TurnWorkspace::<6>::new();
    let mut plan = work.plan();
    leaf.plan(&mut plan).unwrap();
    target.plan(&mut plan);
    home.begin_close().unwrap();
    plan.acquire(Slow, |held| {
        assert!(leaf.resolve(held).unwrap().reference() == subject);
        for mode in [DeliveryMode::Share, DeliveryMode::Transfer] {
            assert_eq!(
                target.deliver(held, leaf, mode),
                Err(Error::Pend(pend::Error::DistributionClosed))
            );
        }
    })
    .unwrap();
    assert!(matches!(
        subject.derive_bind(leaf, unused, Slow),
        Err(Error::Pend(pend::Error::DistributionClosed))
    ));
    assert!(matches!(
        published.issue_bind(unused, Slow),
        Err(Error::Pend(pend::Error::DistributionClosed))
    ));
    assert_eq!(receiver.receipts().result(receive), Ok(None));

    // Seal still admits ordinary use. The domain keeps its exact registration.
    let mut plan = work.plan();
    leaf.plan(&mut plan).unwrap();
    let use_target = pend::UseTarget::new::<super::CageBind>(
        0,
        super::Generation::FIRST,
        0usize,
        super::Generation::FIRST,
    );
    let registered = plan
        .acquire(Slow, |held| leaf.register_use(held, use_target))
        .unwrap()
        .unwrap();
    let close = storage.resume_close().unwrap().unwrap();
    let mut handed_off = false;
    for _ in 0..64 {
        match close.advance_close(Slow).unwrap() {
            CloseProgress::AwaitUse(sweep) => {
                assert_eq!(sweep.pend_id(), root.pend_id());
                assert!(slot.returned().unwrap().is_none());
                let pend::Discovery::Use(original) = sweep.discover(Slow).unwrap() else {
                    panic!("lost registered use")
                };
                assert!(original == registered);
                let mut plan = work.plan();
                registered.plan_branch(&mut plan);
                plan.acquire(Slow, |held| {
                    assert!(registered.check_handoff(held).unwrap());
                    registered.acknowledge_handoff(held);
                    registered.unregister(held).unwrap();
                })
                .unwrap();
                handed_off = true;
            }
            CloseProgress::Retired => break,
            CloseProgress::Pending => {}
        }
    }
    assert!(handed_off);
    let replacement = storage.create().unwrap();
    let returned = slot.returned().unwrap().unwrap();
    let child = returned.take().unwrap();
    assert!(child.reference() == subject);
    assert!(returned.take().is_err());
    assert_eq!(
        returned.retire(Slow),
        Err(Error::Pend(pend::Error::References))
    );
    let mut plan = work.plan();
    leaf.plan(&mut plan).unwrap();
    plan.acquire(Slow, |held| {
        assert!(matches!(leaf.resolve(held), Err(pend::Error::Revoked)))
    })
    .unwrap();
    leaf.release().unwrap();
    leaf_slot.reclaim(leaf.pend_id(), Slow).unwrap();
    root.release().unwrap();
    root_slot.reclaim(root.pend_id(), Slow).unwrap();
    returned.retire(Slow).unwrap();
    let fresh = replacement
        .publish_cage(Box::leak(Box::new(CageStorage::new())), slot, Slow)
        .unwrap();
    assert!(returned.take().is_err());
    assert!(returned.retire(Slow).is_err());
    assert!(published.revoke(Slow).is_err());
    assert!(fresh.issue_bind(unused, Slow).is_ok());
}
