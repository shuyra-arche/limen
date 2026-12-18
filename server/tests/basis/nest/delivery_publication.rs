//! The original shared queue and its independent close duty.
use super::*;
use crate::{
    basis::{
        cage::{CageStorage, ObjectProgress},
        pend::{self, HoldingSlot, RecordCursor, RecordDiscovery},
    },
    utils::{allocator::fund_pend_pool, sync::local},
};
use std::boxed::Box;

#[test]
fn rejected_queue_publication_keeps_owner_and_both_roles_share_one_origin() {
    local::supply::<8>();
    let senders = fund_pend_pool::<Push>();
    let receivers = fund_pend_pool::<Pull>();
    let storage = Box::leak(Box::new(Storage::<1, 1>::new()));
    let (queue, owner, close) = Box::leak(Box::new(Queue::new(storage).unwrap())).split();
    let slot = Box::leak(Box::new(ObjectSlot::new()));
    let rejected = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    rejected.begin_close().unwrap();
    let (owner, error) = owner
        .publish_in(rejected.directory(), slot, TurnMode::Slow)
        .err()
        .unwrap();
    assert_eq!(error, Error::Cage(cage::Error::Shutting));
    assert!(
        queue
            .0
            .acquire(|state| state.publication.pending().is_some())
            .unwrap()
    );
    let home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let publication = owner
        .publish_in(home.directory(), slot, TurnMode::Slow)
        .ok()
        .unwrap();
    let push_receiver = Box::leak(Box::new(HoldingSlot::new()));
    let pull_receiver = Box::leak(Box::new(HoldingSlot::new()));
    let (push, _) = publication
        .issue_push(
            RootSupply::new(senders.supply, push_receiver),
            TurnMode::Slow,
        )
        .unwrap();
    let (pull, _) = publication
        .issue_pull(
            RootSupply::new(receivers.supply, pull_receiver),
            TurnMode::Slow,
        )
        .unwrap();
    assert_eq!(queue.claim(pull, TurnMode::Slow), Ok(None));
    home.begin_close().unwrap();
    assert!(matches!(
        publication.issue_push(
            RootSupply::new(senders.supply, push_receiver),
            TurnMode::Slow
        ),
        Err(Error::Pend(pend::Error::DistributionClosed))
    ));
    assert!(matches!(
        publication.issue_pull(
            RootSupply::new(receivers.supply, pull_receiver),
            TurnMode::Slow
        ),
        Err(Error::Pend(pend::Error::DistributionClosed))
    ));
    assert_eq!(queue.claim(pull, TurnMode::Slow), Ok(None));
    let object = publication.publication();
    object.revoke(TurnMode::Slow).unwrap();
    assert!((0..16).any(|_| object.advance(TurnMode::Slow).unwrap() == ObjectProgress::Detached));
    let returned = slot.returned().unwrap().unwrap();
    let original = returned.take().unwrap();
    let (original, error) = original.settle().err().unwrap();
    assert_eq!(error, Error::Busy);
    close.shut().unwrap();
    original.settle().ok().unwrap();
    push.release().unwrap();
    pull.release().unwrap();
    let RecordDiscovery::Found(root) = returned
        .discover_root(senders.supply, &mut RecordCursor::default(), 64)
        .unwrap()
    else {
        panic!("original Push root");
    };
    assert_eq!(root.pend_id(), push.pend_id());
    root.reclaim(TurnMode::Slow).unwrap();
    let RecordDiscovery::Found(root) = returned
        .discover_root(receivers.supply, &mut RecordCursor::default(), 64)
        .unwrap()
    else {
        panic!("original Pull root");
    };
    assert_eq!(root.pend_id(), pull.pend_id());
    root.reclaim(TurnMode::Slow).unwrap();
    returned.retire(TurnMode::Slow).unwrap();
    senders.finish();
    receivers.finish();
}

#[test]
fn the_last_notice_never_reopens_the_sequence_after_receive() {
    let storage = Box::leak(Box::new(Storage::<3, 1>::new()));
    let mut queue = Queue::new(storage).unwrap();
    let state = queue.0.get_mut();
    state.publication.resolve(());
    state.published = u64::MAX - 1;
    state.received = state.published;
    assert_eq!(state.tail(), Ok(2));
    state.published = u64::MAX;
    state.received = u64::MAX;
    assert_eq!(state.tail(), Err(Error::Exhausted));
    state.publication = Outcome::Vacant;
    assert_eq!(state.tail(), Err(Error::Shut));
}

#[test]
fn closing_a_private_queue_permanently_withdraws_publication() {
    local::supply::<8>();
    let storage = Box::leak(Box::new(Storage::<1, 1>::new()));
    let (_, owner, close) = Box::leak(Box::new(Queue::new(storage).unwrap())).split();
    let home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let slot = Box::leak(Box::new(ObjectSlot::new()));
    assert_eq!(close.drain_at(0), Err(Error::Busy));
    close.shut().unwrap();
    close.shut().unwrap();
    let (owner, error) = owner
        .publish_in(home.directory(), slot, TurnMode::Slow)
        .err()
        .unwrap();
    assert_eq!(error, Error::Shut);
    assert_eq!(close.drain_at(0), Ok(None));
    owner.settle().ok().unwrap();
}
