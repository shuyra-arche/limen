use super::{
    CloseProgress, Error, Limits, Permit, PullOutcome, PullSlot, Queue, QueueObservation, Rights,
};
use crate::{
    basis::{
        cage::{self, CageStorage},
        pend::{
            self, HoldingAccess, HoldingSlot, PendPool, RecordCursor, RecordDiscovery, RootSupply,
        },
    },
    cross::message::Error as DeliveryError,
    utils::sync::treaty::TurnMode::Slow,
};
use std::boxed::Box;

pub(super) fn publish<const N: usize>(
    owner: super::QueueOwner<N>,
    rights: Rights,
    supply: RootSupply<Permit>,
) -> (
    super::PublishedQueue<N>,
    HoldingAccess<Permit>,
    pend::BranchRevoker,
) {
    let home = resident(CageStorage::new()).create().unwrap();
    owner
        .publish_in(
            home.directory(),
            resident(cage::ObjectSlot::new()),
            rights,
            supply,
            Slow,
        )
        .map_err(|(_, error)| error)
        .unwrap()
}

pub(super) fn resident<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

fn reclaim<T>(
    publication: &cage::Published<T>,
    supply: &'static PendPool<Permit>,
    original: pend::PendId,
) {
    let mut cursor = RecordCursor::default();
    for _ in 0..64 {
        match publication.discover_root(supply, &mut cursor, 64).unwrap() {
            RecordDiscovery::Found(record) if record.pend_id() == original => {
                record.reclaim(Slow).unwrap();
                return;
            }
            RecordDiscovery::Found(_) | RecordDiscovery::More => {}
            RecordDiscovery::End => break,
        }
    }
    panic!("original Copy grant must be discoverable");
}

pub(super) fn release<const N: usize>(
    owner: &super::PublishedQueue<N>,
    supply: &'static PendPool<Permit>,
    holdings: &[HoldingAccess<Permit>],
) {
    for &holding in holdings {
        holding.release().unwrap();
        reclaim(owner.publication(), supply, holding.pend_id());
    }
}

#[test]
fn original_fifo_recovers_after_target_close_and_retains_both_results() {
    crate::utils::sync::local::supply::<12>();
    let funding = crate::utils::allocator::fund_pend_pool::<Permit>();
    let queue = resident(Queue::<3>::new());
    let wrong = resident(Queue::<2>::new());
    let limits = Limits {
        message_bytes: 4,
        queued_bytes: 6,
    };
    let other = wrong.create(limits).unwrap();
    let producer = resident(HoldingSlot::<Permit>::new());
    let consumer = resident(HoldingSlot::<Permit>::new());
    let (source, push, _) = publish(
        queue.create(limits).unwrap(),
        Rights::PUSH,
        RootSupply::new(funding.supply, producer),
    );
    let id = source.id();
    let (pull, _) = source
        .issue(
            push,
            Rights::PULL.union(Rights::PEEK).union(Rights::DELETE),
            RootSupply::new(funding.supply, consumer),
            Slow,
        )
        .unwrap();
    assert_eq!(queue.delete(id, push, Slow), Err(Error::Rights));
    let first = queue.reserve(id, push, 4, Slow).unwrap();
    assert_eq!(queue.reserve(id, push, 3, Slow), Err(Error::Capacity));
    let second = queue.reserve(id, push, 2, Slow).unwrap();
    let later = queue.publish(second, push, b"CD", Slow).unwrap();
    assert_eq!(queue.peek(id, pull, Slow), Ok(QueueObservation::Waiting));

    let a = resident(CageStorage::new()).create().unwrap();
    let request = resident(PullSlot::new());
    let target = a.reserve_bytes(id, 4).unwrap();
    assert!(matches!(
        queue.claim(id, pull, &a, target, request, Slow),
        Err(DeliveryError::Copy(Error::Busy))
    ));
    assert!(
        request.current().unwrap().is_none(),
        "failed Claim did not publish Pull"
    );
    // A third slot is free. Only the logical byte charge can reject this push.
    assert_eq!(
        queue.publish(first, push, b"ABC", Slow),
        Err(Error::Conflict)
    );
    assert_eq!(queue.reserve(id, push, 1, Slow), Err(Error::Capacity));
    let original = queue.publish(first, push, b"ABCD", Slow).unwrap();
    assert_eq!(original.0, first.0);
    assert_eq!(queue.cancel(first, push), Err(Error::Conflict));
    assert_eq!(
        queue.publish(first, push, b"ABCD", Slow),
        Err(Error::Conflict)
    );
    let key = queue.claim(id, pull, &a, target, request, Slow).unwrap();
    assert!(request.current().unwrap() == Some(key));
    assert!(queue.claim(id, pull, &a, target, request, Slow).unwrap() == key);
    let other_target = a.reserve_bytes(id, 4).unwrap();
    assert!(matches!(
        queue.claim(id, pull, &a, other_target, request, Slow),
        Err(DeliveryError::Copy(Error::Conflict))
    ));
    assert_eq!(a.receipts().bytes_result(other_target), Ok(None));
    a.receipts().cancel(other_target).unwrap();
    a.receipts().forget(other_target).unwrap();
    assert_eq!(
        wrong.receive(key, Slow),
        Err(DeliveryError::Copy(Error::Gone))
    );
    assert_eq!(queue.peek(id, pull, Slow), Ok(QueueObservation::Claimed));
    assert_eq!(queue.reserve(id, push, 1, Slow), Err(Error::Capacity));
    a.begin_close().unwrap();
    assert_eq!(
        queue.receive(key, Slow),
        Err(DeliveryError::Cage(cage::Error::Shutting))
    );
    assert_eq!(queue.recover(key, Slow), Ok(PullOutcome::Cancelled));
    assert_eq!(queue.reserve(id, push, 1, Slow), Err(Error::Capacity));
    assert_eq!(
        queue.peek(id, pull, Slow),
        Ok(QueueObservation::Ready {
            message: original,
            length: 4
        })
    );
    assert_eq!(
        a.receipts().bytes_result(target),
        Err(cage::Error::Cancelled)
    );
    a.receipts().cancel(target).unwrap();
    a.receipts().forget(target).unwrap();
    assert_eq!(key.recall(), Ok(Some(PullOutcome::Cancelled)));
    assert_eq!(queue.recover(key, Slow), Ok(PullOutcome::Cancelled));
    key.forget().unwrap();

    let b = resident(CageStorage::new()).create().unwrap();
    // The destination is fixed when issued. Check the queue before capacity
    // and both before reading a possibly recycled Cage receipt.
    let foreign = b.reserve_bytes(other.id(), 1).unwrap();
    let short = b.reserve_bytes(id, 3).unwrap();
    let previous = b.reserve_bytes(id, 4).unwrap();
    let payload = b.reserve_payload(id, 4).unwrap();
    let refuse = |receive, expected| {
        assert!(matches!(
            queue.claim(id, pull, &b, receive, request, Slow),
            Err(DeliveryError::Cage(error)) if error == expected
        ));
        assert!(request.current().unwrap().is_none());
        assert_eq!(
            queue.peek(id, pull, Slow),
            Ok(QueueObservation::Ready {
                message: original,
                length: 4
            })
        );
    };
    refuse(foreign, cage::Error::TypeMismatch);
    refuse(short, cage::Error::Capacity);
    refuse(payload, cage::Error::TypeMismatch);
    assert!(matches!(
        b.receipts().payload_result(previous),
        Err(cage::Error::TypeMismatch)
    ));
    assert_eq!(
        b.receipts().bytes_result(payload),
        Err(cage::Error::TypeMismatch)
    );
    for (receive, expected) in [
        (foreign, cage::Error::TypeMismatch),
        (short, cage::Error::Capacity),
        (previous, cage::Error::Cancelled),
        (payload, cage::Error::TypeMismatch),
    ] {
        assert_eq!(b.receipts().cancel(receive), Ok(cage::Cancel::Cancelled));
        refuse(receive, expected);
        b.receipts().forget(receive).unwrap();
    }
    let target = b.reserve_bytes(id, 5).unwrap();
    let slot = |r| cage::LocalReceive::from(r).slot();
    assert_eq!(slot(foreign), slot(target));
    refuse(foreign, cage::Error::TypeMismatch);
    refuse(short, cage::Error::Capacity);
    refuse(previous, cage::Error::StaleReceive);
    refuse(payload, cage::Error::TypeMismatch);
    assert_eq!(b.receipts().bytes_result(target), Ok(None));
    let restored = queue.claim(id, pull, &b, target, request, Slow).unwrap();
    assert!(
        restored != key,
        "same Pull slot must publish a new generation"
    );
    // A late cancellation names the previous Pull, even at the same FIFO head.
    assert_eq!(queue.recover(key, Slow), Err(Error::Gone));
    assert_eq!(queue.peek(id, pull, Slow), Ok(QueueObservation::Claimed));
    assert_eq!(key.forget(), Err(Error::Gone));
    assert!(request.current().unwrap() == Some(restored));
    assert_eq!(restored.recall(), Ok(None));
    let result = queue.receive(restored, Slow).unwrap();
    assert_eq!(result, PullOutcome::Delivered);
    let refunded = queue.reserve(id, push, 4, Slow).unwrap();
    assert_eq!(refunded.0.slot(), first.0.slot());
    assert_ne!(refunded.0.generation(), first.0.generation());
    assert_eq!(queue.cancel(first, push), Err(Error::Gone));
    assert_eq!(queue.publish(first, push, b"ABCD", Slow), Err(Error::Gone));
    assert_eq!(queue.reserve(id, push, 1, Slow), Err(Error::Capacity));
    queue.cancel(refunded, push).unwrap();
    assert!(queue.claim(id, pull, &b, target, request, Slow).unwrap() == restored);
    let received = b.receipts().bytes_result(target).unwrap().unwrap();
    assert_eq!(received.message, original);
    assert_eq!(received.producer, super::ProducerId::Kernel(push.pend_id()));
    assert_eq!(
        queue.receive(key, Slow),
        Err(DeliveryError::Copy(Error::Gone))
    );
    assert_eq!(
        wrong.receive(restored, Slow),
        Err(DeliveryError::Copy(Error::Gone))
    );
    assert_eq!(
        b.receipts()
            .bytes_result(target)
            .unwrap()
            .unwrap()
            .as_slice(),
        b"ABCD"
    );
    assert_eq!(
        queue.peek(id, pull, Slow),
        Ok(QueueObservation::Ready {
            message: later,
            length: 2
        })
    );

    queue.delete(id, pull, Slow).unwrap();
    assert_eq!(queue.advance_close(id, Slow), Ok(CloseProgress::Pending));
    assert_eq!(queue.advance_close(id, Slow), Ok(CloseProgress::Retired));
    assert_eq!(queue.receive(restored, Slow), Ok(result));
    restored.forget().unwrap();
    assert_eq!(
        b.receipts()
            .bytes_result(target)
            .unwrap()
            .unwrap()
            .as_slice(),
        b"ABCD"
    );
    b.receipts().forget(target).unwrap();
    assert_eq!(
        b.receipts().bytes_result(target),
        Err(cage::Error::StaleReceive)
    );
    assert_eq!(queue.peek(id, pull, Slow), Err(Error::Gone));
    release(&source, funding.supply, &[push, pull]);
    funding.finish();
}

#[test]
fn pooled_producer_retains_its_original_reservation_and_refunds_the_record() {
    crate::utils::sync::local::supply::<12>();
    let funding = crate::utils::allocator::fund_pend_pool::<Permit>();
    let capacity = funding.records.capacity().unwrap().free;
    assert!(capacity >= 3);
    let queue = resident(Queue::<1>::new());
    let private = queue
        .create(Limits {
            message_bytes: 4,
            queued_bytes: 4,
        })
        .unwrap();
    let id = private.id();
    let home = resident(CageStorage::new()).create().unwrap();
    let object = resident(cage::ObjectSlot::new());
    let receiver = resident(HoldingSlot::new());
    let mut reserved = std::vec::Vec::new();
    for _ in 0..capacity {
        let mut slot = None;
        funding.records.reserve(&mut slot).unwrap();
        reserved.push(slot.unwrap());
    }
    let (private, error) = private
        .publish_in(
            home.directory(),
            object,
            Rights::ALL,
            RootSupply::new(funding.supply, receiver),
            Slow,
        )
        .err()
        .unwrap();
    assert!(matches!(
        error,
        Error::Pend(pend::Error::Pool(
            crate::utils::allocator::treaty::pool::Error::Full
        ))
    ));
    assert_eq!(private.id(), id);
    for slot in reserved {
        slot.cancel().ok().unwrap();
    }
    assert_eq!(funding.records.capacity().unwrap().free, capacity);
    let (owner, first, revoker) = private
        .publish_in(
            home.directory(),
            object,
            Rights::ALL,
            RootSupply::new(funding.supply, receiver),
            Slow,
        )
        .map_err(|(_, error)| error)
        .unwrap();
    assert_eq!(funding.records.capacity().unwrap().free, capacity - 1);
    assert!(matches!(
        owner.issue(
            first,
            Rights::ALL,
            RootSupply::new(funding.supply, receiver),
            Slow
        ),
        Err(Error::Pend(pend::Error::Installed))
    ));
    assert_eq!(funding.records.capacity().unwrap().free, capacity - 1);
    let (anchor, _) = owner
        .issue(
            first,
            Rights::PEEK,
            RootSupply::new(funding.supply, resident(HoldingSlot::new())),
            Slow,
        )
        .unwrap();
    let original = queue.reserve(id, first, 4, Slow).unwrap();
    assert_eq!(queue.advance_producer(id, Slow), Ok(false));
    assert_eq!(queue.peek(id, first, Slow), Ok(QueueObservation::Waiting));

    revoker.revoke().unwrap();
    assert_eq!(
        queue.publish(original, first, b"lost", Slow),
        Err(Error::Pend(pend::Error::Revoked))
    );
    assert_eq!(queue.advance_producer(id, Slow), Ok(true));
    first.release().unwrap();
    let mut cursor = RecordCursor::default();
    let old = loop {
        match owner
            .publication()
            .discover_root(funding.supply, &mut cursor, 64)
            .unwrap()
        {
            RecordDiscovery::Found(record) if record.pend_id() == first.pend_id() => {
                break record;
            }
            RecordDiscovery::Found(_) | RecordDiscovery::More => {}
            RecordDiscovery::End => panic!("original released root remains in its actual supply"),
        }
    };

    // The independent receiving position may be reused while the old
    // record and its original retirement authority still exist.
    let (next, _) = owner
        .issue(
            anchor,
            Rights::ALL,
            RootSupply::new(funding.supply, receiver),
            Slow,
        )
        .unwrap();
    assert_ne!(first.pend_id(), next.pend_id());
    assert_eq!(funding.records.capacity().unwrap().free, capacity - 3);
    old.reclaim(Slow).unwrap();
    assert_eq!(funding.records.capacity().unwrap().free, capacity - 2);
    assert_eq!(old.reclaim(Slow), Err(pend::Error::Receiver));
    assert!(queue.peek(id, first, Slow).is_err());
    let replacement = queue.reserve(id, next, 4, Slow).unwrap();
    assert_eq!(queue.cancel(original, first), Err(Error::Gone));
    let message = queue.publish(replacement, next, b"next", Slow).unwrap();
    assert_eq!(
        queue.peek(id, next, Slow),
        Ok(QueueObservation::Ready { message, length: 4 })
    );
    queue.delete(id, next, Slow).unwrap();
    assert_eq!(queue.advance_close(id, Slow), Ok(CloseProgress::Pending));
    assert_eq!(queue.advance_close(id, Slow), Ok(CloseProgress::Retired));
    release(&owner, funding.supply, &[next, anchor]);
    assert_eq!(funding.records.capacity().unwrap().free, capacity);
    funding.finish();
}

#[test]
fn revocation_retires_only_the_unpublished_original_production() {
    crate::utils::sync::local::supply::<12>();
    let funding = crate::utils::allocator::fund_pend_pool::<Permit>();
    let queue = resident(Queue::<2>::new());
    let (owner, payload, revoke) = publish(
        queue
            .create(Limits {
                message_bytes: 4,
                queued_bytes: 4,
            })
            .unwrap(),
        Rights::PUSH,
        RootSupply::new(funding.supply, resident(HoldingSlot::new())),
    );
    let id = owner.id();
    let (replacement, _) = owner
        .issue(
            payload,
            Rights::PUSH,
            RootSupply::new(funding.supply, resident(HoldingSlot::new())),
            Slow,
        )
        .unwrap();
    let old = queue.reserve(id, payload, 4, Slow).unwrap();
    revoke.revoke().unwrap();
    assert_eq!(
        queue.publish(old, payload, b"lost", Slow),
        Err(Error::Pend(pend::Error::Revoked))
    );
    assert_eq!(queue.advance_producer(id, Slow), Ok(true));
    let new = queue.reserve(id, replacement, 4, Slow).unwrap();
    assert_eq!(queue.cancel(old, payload), Err(Error::Gone));
    assert!(queue.publish(new, replacement, b"next", Slow).is_ok());
    release(&owner, funding.supply, &[payload, replacement]);
    funding.finish();
}

#[test]
fn revoked_pull_recovers_the_original_head_without_transferring_its_rights() {
    crate::utils::sync::local::supply::<12>();
    let funding = crate::utils::allocator::fund_pend_pool::<Permit>();
    let queue = resident(Queue::<1>::new());
    let (owner, push, _) = publish(
        queue
            .create(Limits {
                message_bytes: 2,
                queued_bytes: 2,
            })
            .unwrap(),
        Rights::PUSH,
        RootSupply::new(funding.supply, resident(HoldingSlot::new())),
    );
    let id = owner.id();
    let (original, revoke) = owner
        .issue(
            push,
            Rights::PULL,
            RootSupply::new(funding.supply, resident(HoldingSlot::new())),
            Slow,
        )
        .unwrap();
    let (next, _) = owner
        .issue(
            push,
            Rights::PULL,
            RootSupply::new(funding.supply, resident(HoldingSlot::new())),
            Slow,
        )
        .unwrap();
    let position = queue.reserve(id, push, 2, Slow).unwrap();
    let message = queue.publish(position, push, b"OK", Slow).unwrap();
    let target = resident(CageStorage::new()).create().unwrap();
    let receive = target.reserve_bytes(id, 2).unwrap();
    let a = resident(PullSlot::new());
    let b = resident(PullSlot::new());
    let key = queue
        .claim(id, original, &target, receive, a, Slow)
        .unwrap();
    assert_eq!(queue.advance_claim(id, Slow), Ok(false));
    assert_eq!(key.recall(), Ok(None));
    assert_eq!(target.receipts().bytes_result(receive), Ok(None));
    revoke.revoke().unwrap();
    assert_eq!(
        queue.receive(key, Slow),
        Err(DeliveryError::Copy(Error::Pend(pend::Error::Revoked)))
    );
    assert_eq!(queue.advance_claim(id, Slow), Ok(true));
    assert_eq!(queue.advance_claim(id, Slow), Ok(false));
    assert_eq!(key.recall(), Ok(Some(PullOutcome::Cancelled)));
    assert_eq!(
        target.receipts().bytes_result(receive),
        Err(cage::Error::Cancelled)
    );
    assert!(matches!(
        queue.claim(id, next, &target, receive, b, Slow),
        Err(DeliveryError::Cage(cage::Error::Cancelled))
    ));
    target.receipts().forget(receive).unwrap();
    let receive = target.reserve_bytes(id, 2).unwrap();
    let next_key = queue.claim(id, next, &target, receive, b, Slow).unwrap();
    assert!(next_key != key, "first generations at different Pull slots");
    assert_eq!(key.recall(), Ok(Some(PullOutcome::Cancelled)));
    assert_eq!(next_key.recall(), Ok(None));
    assert_eq!(queue.receive(next_key, Slow), Ok(PullOutcome::Delivered));
    let result = target.receipts().bytes_result(receive).unwrap().unwrap();
    assert_eq!(result.message, message);
    assert_eq!(result.producer, super::ProducerId::Kernel(push.pend_id()));
    assert_eq!(
        target
            .receipts()
            .bytes_result(receive)
            .unwrap()
            .unwrap()
            .as_slice(),
        b"OK"
    );
    release(&owner, funding.supply, &[push, original, next]);
    funding.finish();
}

#[test]
fn closing_queue_keeps_its_identity_until_retirement_then_rejects_old_generation() {
    crate::utils::sync::local::supply::<12>();
    let funding = crate::utils::allocator::fund_pend_pool::<Permit>();
    let queue = resident(Queue::<1>::new());
    let limits = Limits {
        message_bytes: 4,
        queued_bytes: 4,
    };
    let (owner, permit, _) = publish(
        queue.create(limits).unwrap(),
        Rights::ALL,
        RootSupply::new(funding.supply, resident(HoldingSlot::new())),
    );
    let id = owner.id();

    queue.delete(id, permit, Slow).unwrap();
    queue.delete(id, permit, Slow).unwrap();
    assert_eq!(queue.peek(id, permit, Slow), Ok(QueueObservation::Retiring));
    assert_eq!(queue.reserve(id, permit, 4, Slow), Err(Error::Shutting));
    assert!(matches!(queue.create(limits), Err(Error::Conflict)));
    assert_eq!(queue.advance_close(id, Slow), Ok(CloseProgress::Retired));
    assert_eq!(queue.peek(id, permit, Slow), Err(Error::Gone));

    let (replacement, current, _) = publish(
        queue.create(limits).unwrap(),
        Rights::ALL,
        RootSupply::new(funding.supply, resident(HoldingSlot::new())),
    );
    assert_ne!(replacement.id(), id);
    assert_eq!(queue.peek(id, permit, Slow), Err(Error::Gone));
    assert_eq!(
        queue.peek(replacement.id(), current, Slow),
        Ok(QueueObservation::Empty)
    );
    release(&owner, funding.supply, &[permit]);
    release(&replacement, funding.supply, &[current]);
    funding.finish();
}

#[test]
fn a_closed_queue_cannot_retire_before_its_last_observation() {
    crate::utils::sync::local::supply::<12>();
    let funding = crate::utils::allocator::fund_pend_pool::<Permit>();
    use crate::{
        basis::{
            copy::CopyWaits,
            sign::{Member, Tocks, WaitOutcome, WaitSetId},
        },
        utils::sync::treaty::TurnWorkspace,
    };

    let queue = resident(Queue::<1>::new());
    let waits = CopyWaits::<1>::new();
    let (owner, delete, _) = publish(
        queue
            .create(Limits {
                message_bytes: 4,
                queued_bytes: 4,
            })
            .unwrap(),
        Rights::DELETE,
        RootSupply::new(funding.supply, resident(HoldingSlot::new())),
    );
    let id = owner.id();
    let mut tocks = Tocks::<_, 1>::new();
    let member = Member {
        wait: tocks.arm(WaitSetId(1), id).unwrap(),
        index: 0,
    };
    let mut workspace = TurnWorkspace::<2>::new();
    let mut plan = workspace.plan();
    queue.plan(&mut plan);
    waits.plan(&mut plan);
    let link = plan
        .acquire(Slow, |held| {
            queue.check_observation(held, id, waits.owner()).unwrap();
            let link = waits.reserve(held, id, member).unwrap();
            link.publish(held, member, None, |held| waits.local(held));
            queue.retain_observation(held, id, waits.owner());
            link
        })
        .unwrap();

    queue.delete(id, delete, Slow).unwrap();
    assert_eq!(queue.advance_close(id, Slow), Ok(CloseProgress::Pending));
    let mut plan = workspace.plan();
    queue.plan(&mut plan);
    waits.plan(&mut plan);
    plan.acquire(Slow, |held| {
        assert_eq!(
            queue.observation(held, id, waits.owner()),
            Ok(Some(WaitOutcome::SourceShut))
        );
        waits.local(held).retire(link, member);
        queue.release_observation(held, id, waits.owner());
    })
    .unwrap();
    assert_eq!(queue.advance_close(id, Slow), Ok(CloseProgress::Retired));
    release(&owner, funding.supply, &[delete]);
    funding.finish();
}

#[test]
fn original_cage_returns_queue_with_pending_producer_and_retained_holding() {
    crate::utils::sync::local::supply::<10>();
    let funding = crate::utils::allocator::fund_pend_pool::<Permit>();
    let queue = resident(Queue::<1>::new());
    let limits = Limits {
        message_bytes: 4,
        queued_bytes: 4,
    };
    let home = resident(CageStorage::new()).create().unwrap();
    let slot = resident(cage::ObjectSlot::new());
    let root = resident(HoldingSlot::new());
    let spare = resident(HoldingSlot::new());
    let private = queue.create(limits).unwrap();
    let id = private.id();
    let closing = resident(CageStorage::new()).create().unwrap();
    closing.begin_close().unwrap();
    let (private, error) = private
        .publish_in(
            closing.directory(),
            slot,
            Rights::PUSH,
            RootSupply::new(funding.supply, root),
            Slow,
        )
        .err()
        .unwrap();
    assert_eq!(error, Error::Cage(cage::Error::Shutting));
    assert_eq!(private.id(), id);
    let (published, push, revoker) = private
        .publish_in(
            home.directory(),
            slot,
            Rights::PUSH,
            RootSupply::new(funding.supply, root),
            Slow,
        )
        .map_err(|(_, error)| error)
        .unwrap();
    home.begin_close().unwrap();
    assert!(matches!(
        published.issue(
            push,
            Rights::PEEK,
            RootSupply::new(funding.supply, spare),
            Slow
        ),
        Err(Error::Pend(pend::Error::DistributionClosed))
    ));
    let reservation = queue.reserve(id, push, 4, Slow).unwrap();
    assert!((0..16).any(|_| home.advance_close(Slow).unwrap() == cage::CloseProgress::Retired));
    assert_eq!(
        queue.publish(reservation, push, b"late", Slow),
        Err(Error::Pend(pend::Error::Revoked))
    );
    assert_eq!(queue.advance_producer(id, Slow), Ok(true));
    let returned = slot.returned().unwrap().unwrap();
    let owner = returned.take().unwrap();
    assert_eq!(owner.id(), id);
    owner.begin_close().unwrap();
    assert_eq!(queue.advance_close(id, Slow), Ok(CloseProgress::Retired));
    let fresh = queue.create(limits).unwrap();
    assert_ne!(fresh.id(), id);
    assert_eq!(owner.begin_close(), Err(Error::Gone));
    assert_eq!(
        returned.retire(Slow),
        Err(cage::Error::Pend(pend::Error::References))
    );
    push.release().unwrap();
    let mut cursor = RecordCursor::default();
    let RecordDiscovery::Found(record) = returned
        .discover_root(funding.supply, &mut cursor, 64)
        .unwrap()
    else {
        panic!("returned Queue must retain its original root");
    };
    assert_eq!(record.pend_id(), revoker.pend_id());
    record.reclaim(Slow).unwrap();
    returned.retire(Slow).unwrap();
    funding.finish();
}

#[test]
fn cancelled_middle_and_stale_receive_do_not_change_successor_ownership() {
    crate::utils::sync::local::supply::<12>();
    let funding = crate::utils::allocator::fund_pend_pool::<Permit>();
    let queue = resident(Queue::<3>::new());
    let (owner, permit, _) = publish(
        queue
            .create(Limits {
                message_bytes: 2,
                queued_bytes: 6,
            })
            .unwrap(),
        Rights::ALL,
        RootSupply::new(funding.supply, resident(HoldingSlot::new())),
    );
    let id = owner.id();
    let first = queue.reserve(id, permit, 2, Slow).unwrap();
    let middle = queue.reserve(id, permit, 2, Slow).unwrap();
    let third = queue.reserve(id, permit, 2, Slow).unwrap();
    assert_eq!(queue.reserve(id, permit, 2, Slow), Err(Error::Capacity));
    queue.cancel(middle, permit).unwrap();
    let third = queue.publish(third, permit, b"CD", Slow).unwrap();
    let tail = queue.reserve(id, permit, 2, Slow).unwrap();
    assert_ne!(middle, tail);
    assert_eq!(queue.publish(middle, permit, b"XX", Slow), Err(Error::Gone));
    let tail = queue.publish(tail, permit, b"EF", Slow).unwrap();
    assert_eq!(queue.peek(id, permit, Slow), Ok(QueueObservation::Waiting));
    let first = queue.publish(first, permit, b"AB", Slow).unwrap();

    let cage = resident(CageStorage::new()).create().unwrap();
    let request = resident(PullSlot::new());
    let old = cage.reserve_bytes(id, 2).unwrap();
    let original = queue.claim(id, permit, &cage, old, request, Slow).unwrap();
    cage.receipts().cancel(old).unwrap();
    cage.receipts().forget(old).unwrap();
    let next = cage.reserve_bytes(id, 2).unwrap();
    assert_eq!(queue.recover(original, Slow), Ok(PullOutcome::Cancelled));
    assert_eq!(cage.receipts().bytes_result(next), Ok(None));
    original.forget().unwrap();

    let key = queue.claim(id, permit, &cage, next, request, Slow).unwrap();
    let result = queue.receive(key, Slow).unwrap();
    assert_eq!(result, PullOutcome::Delivered);
    assert_eq!(
        cage.receipts().bytes_result(next).unwrap().unwrap().message,
        first
    );
    assert_eq!(queue.recover(key, Slow), Ok(result));
    assert_eq!(
        cage.receipts()
            .bytes_result(next)
            .unwrap()
            .unwrap()
            .as_slice(),
        b"AB"
    );
    cage.receipts().forget(next).unwrap();
    assert_eq!(queue.receive(key, Slow), Ok(PullOutcome::Delivered));
    key.forget().unwrap();

    for (message, bytes) in [(third, b"CD"), (tail, b"EF")] {
        assert_eq!(
            queue.peek(id, permit, Slow),
            Ok(QueueObservation::Ready { message, length: 2 })
        );
        let receive = cage.reserve_bytes(id, 2).unwrap();
        let key = queue
            .claim(id, permit, &cage, receive, request, Slow)
            .unwrap();
        assert_eq!(queue.receive(key, Slow), Ok(PullOutcome::Delivered));
        assert_eq!(
            cage.receipts()
                .bytes_result(receive)
                .unwrap()
                .unwrap()
                .message,
            message
        );
        assert_eq!(
            cage.receipts()
                .bytes_result(receive)
                .unwrap()
                .unwrap()
                .as_slice(),
            bytes
        );
        cage.receipts().forget(receive).unwrap();
        key.forget().unwrap();
    }
    assert_eq!(queue.peek(id, permit, Slow), Ok(QueueObservation::Empty));
    queue.delete(id, permit, Slow).unwrap();
    assert_eq!(queue.advance_close(id, Slow), Ok(CloseProgress::Retired));
    release(&owner, funding.supply, &[permit]);
    funding.finish();
}

#[test]
fn ending_bound_producer_refunds_only_its_original_reservation() {
    use crate::{
        basis::{
            copy::{Bytes, Producer},
            pend::{HOLDING_PINS, HOLDING_TURNS},
            unit::{self, End, room_units},
        },
        utils::sync::treaty::TurnWorkspace,
    };

    crate::utils::sync::local::supply::<12>();
    let funding = crate::utils::allocator::fund_pend_pool::<Permit>();
    let queue = resident(Queue::<2>::new());
    let (owner, holding, _) = publish(
        queue
            .create(Limits {
                message_bytes: 2,
                queued_bytes: 4,
            })
            .unwrap(),
        Rights::ALL,
        RootSupply::new(funding.supply, resident(HoldingSlot::new())),
    );
    let id = owner.id();
    let (units, ids) = room_units::<2>();
    let units = resident(units);
    let producer = Producer::bound(holding, units.locator(ids[0]).unwrap());
    let other = Producer::bound(holding, units.locator(ids[1]).unwrap());

    let mut work = TurnWorkspace::<{ 2 + HOLDING_TURNS }>::new();
    let mut pins = [const { None }; HOLDING_PINS];
    let mut plan = work.plan_with_pins(&mut pins);
    queue.plan(&mut plan);
    producer.plan(&mut plan).unwrap();
    let original = plan
        .acquire(Slow, |held| queue.reserve_bound(held, id, producer, 2))
        .unwrap()
        .unwrap();
    assert_eq!(queue.advance_producer(id, Slow), Ok(false));
    assert_eq!(
        queue.publish(original, holding, b"NO", Slow),
        Err(Error::Conflict)
    );
    assert_eq!(queue.cancel(original, holding), Err(Error::Conflict));

    let mut plan = work.plan_with_pins(&mut pins);
    queue.plan(&mut plan);
    other.plan(&mut plan).unwrap();
    assert_eq!(
        plan.acquire(Slow, |held| {
            queue.publish_bound(held, original, other, Bytes::from_slice(b"NO").unwrap())
        })
        .unwrap(),
        Err(Error::Conflict)
    );
    let successor = queue.reserve(id, holding, 2, Slow).unwrap();
    let successor = queue.publish(successor, holding, b"OK", Slow).unwrap();
    assert_eq!(queue.peek(id, holding, Slow), Ok(QueueObservation::Waiting));

    units
        .state
        .acquire(|records| records.begin_end(ids[0], End::Cancelled))
        .unwrap()
        .unwrap();
    let mut plan = work.plan_with_pins(&mut pins);
    queue.plan(&mut plan);
    producer.plan(&mut plan).unwrap();
    assert_eq!(
        plan.acquire(Slow, |held| {
            queue.publish_bound(held, original, producer, Bytes::from_slice(b"NO").unwrap())
        })
        .unwrap(),
        Err(Error::Unit(unit::Error::NotLive))
    );
    assert!((0..2).any(|_| queue.advance_producer(id, Slow).unwrap()));
    assert_eq!(
        queue.peek(id, holding, Slow),
        Ok(QueueObservation::Ready {
            message: successor,
            length: 2,
        })
    );
    let replacement = queue.reserve(id, holding, 2, Slow).unwrap();
    assert_ne!(replacement, original);
    assert_eq!(queue.cancel(original, holding), Err(Error::Gone));
    queue.cancel(replacement, holding).unwrap();
    queue.delete(id, holding, Slow).unwrap();
    assert_eq!(queue.advance_close(id, Slow), Ok(CloseProgress::Pending));
    assert_eq!(queue.advance_close(id, Slow), Ok(CloseProgress::Retired));
    release(&owner, funding.supply, &[holding]);
    funding.finish();
}

#[test]
fn last_grant_closes_after_child_and_transferred_holding_end() {
    use crate::cross::message::ServiceProgress;

    crate::utils::sync::local::supply::<12>();
    let funding = crate::utils::allocator::fund_pend_pool::<Permit>();
    let queue = resident(Queue::<2>::new());
    let (owner, parent, _) = publish(
        queue
            .create(Limits {
                message_bytes: 2,
                queued_bytes: 4,
            })
            .unwrap(),
        Rights::ALL,
        RootSupply::new(funding.supply, resident(HoldingSlot::new())),
    );
    let id = owner.id();
    let (child, _) = queue
        .derive_permit(
            parent,
            funding.supply,
            resident(HoldingSlot::new()),
            Rights::PUSH,
            Slow,
        )
        .unwrap();
    let shared = queue
        .share_permit(child, resident(HoldingSlot::new()), Slow)
        .unwrap();
    child.release().unwrap();
    parent.release().unwrap();
    assert_eq!(queue.collect_grants(id, 4), Ok(1));
    let transferred = queue
        .transfer_permit(shared, resident(HoldingSlot::new()), Slow)
        .unwrap();
    assert_eq!(queue.collect_grants(id, 4), Ok(0));
    let reservation = queue.reserve(id, transferred, 2, Slow).unwrap();
    queue
        .publish(reservation, transferred, b"OK", Slow)
        .unwrap();

    transferred.release().unwrap();
    // Retaining the publication cannot resurrect the zero-holder queue,
    // even before its weak index has discovered the last withdrawal.
    assert!(
        owner
            .issue(
                parent,
                Rights::ALL,
                RootSupply::new(funding.supply, resident(HoldingSlot::new())),
                Slow,
            )
            .is_err()
    );
    assert_eq!(queue.collect_grants(id, 4), Ok(1));
    assert_eq!(queue.service(id, Slow), Ok(ServiceProgress::Shutting));
    assert_eq!(queue.service(id, Slow), Ok(ServiceProgress::Retired));
    assert_eq!(queue.collect_grants(id, 4), Err(Error::Gone));

    let mut cursor = RecordCursor::default();
    let mut reclaimed = false;
    for _ in 0..64 {
        match funding.supply.discover_child(&mut cursor, 64).unwrap() {
            RecordDiscovery::Found(record) if record.pend_id() == child.pend_id() => {
                record.reclaim(Slow).unwrap();
                reclaimed = true;
                break;
            }
            RecordDiscovery::Found(_) | RecordDiscovery::More => {}
            RecordDiscovery::End => break,
        }
    }
    assert!(reclaimed);
    reclaim(owner.publication(), funding.supply, parent.pend_id());
    funding.finish();
}

#[test]
fn trusted_inline_length_and_byte_accounting_keep_original_positions() {
    crate::utils::sync::local::supply::<12>();
    let funding = crate::utils::allocator::fund_pend_pool::<Permit>();
    let queue = resident(Queue::<3>::new());
    let (owner, grant, _) = publish(
        queue
            .create(Limits {
                message_bytes: usize::MAX,
                queued_bytes: usize::MAX,
            })
            .unwrap(),
        Rights::ALL,
        RootSupply::new(funding.supply, resident(HoldingSlot::new())),
    );
    let id = owner.id();
    let empty = queue.reserve(id, grant, 0, Slow).unwrap();
    let empty = queue.publish(empty, grant, &[], Slow).unwrap();
    let large = queue
        .reserve(id, grant, super::INLINE_BYTES + 1, Slow)
        .unwrap();
    let out_of_line = [0xa5; super::INLINE_BYTES + 1];
    assert_eq!(
        queue.publish(large, grant, &out_of_line, Slow),
        Err(Error::Capacity)
    );
    // A rejected inline publication neither removes its reservation nor
    // returns that slot. There is exactly one unused position.
    let spare = queue.reserve(id, grant, 1, Slow).unwrap();
    assert_eq!(queue.reserve(id, grant, 1, Slow), Err(Error::Capacity));
    queue.cancel(spare, grant).unwrap();
    queue.cancel(large, grant).unwrap();
    let full = queue.reserve(id, grant, super::INLINE_BYTES, Slow).unwrap();
    assert_eq!(
        queue.reserve(id, grant, usize::MAX, Slow),
        Err(Error::Capacity)
    );
    let bytes = [0x59; super::INLINE_BYTES];
    queue.publish(full, grant, &bytes, Slow).unwrap();
    assert_eq!(
        queue.peek(id, grant, Slow),
        Ok(QueueObservation::Ready {
            message: empty,
            length: 0
        })
    );
    queue.delete(id, grant, Slow).unwrap();
    assert_eq!(queue.advance_close(id, Slow), Ok(CloseProgress::Pending));
    let mut retired = false;
    for _ in 0..4 {
        if queue.advance_close(id, Slow).unwrap() == CloseProgress::Retired {
            retired = true;
            break;
        }
    }
    assert!(retired);
    release(&owner, funding.supply, &[grant]);
    funding.finish();
}

#[test]
fn two_observers_of_one_message_receive_only_their_own_results() {
    crate::utils::sync::local::supply::<12>();
    let funding = crate::utils::allocator::fund_pend_pool::<Permit>();
    let queue = resident(Queue::<1>::new());
    let (owner, push, _) = publish(
        queue
            .create(Limits {
                message_bytes: 4,
                queued_bytes: 4,
            })
            .unwrap(),
        Rights::PUSH,
        RootSupply::new(funding.supply, resident(HoldingSlot::new())),
    );
    let id = owner.id();
    let issue = || {
        owner
            .issue(
                push,
                Rights::PULL.union(Rights::PEEK).union(Rights::DELETE),
                RootSupply::new(funding.supply, resident(HoldingSlot::new())),
                Slow,
            )
            .unwrap()
            .0
    };
    let left = issue();
    let right = issue();
    let a = resident(CageStorage::new()).create().unwrap();
    let b = resident(CageStorage::new()).create().unwrap();
    for (winner, loser, first, second) in [(left, right, &a, &b), (right, left, &b, &a)] {
        let reservation = queue.reserve(id, push, 4, Slow).unwrap();
        let original = queue.publish(reservation, push, b"same", Slow).unwrap();
        for observer in [left, right] {
            assert_eq!(
                queue.peek(id, observer, Slow),
                Ok(QueueObservation::Ready {
                    message: original,
                    length: 4
                })
            );
        }
        let target = first.reserve_bytes(id, 4).unwrap();
        let other = second.reserve_bytes(id, 4).unwrap();
        let lost = resident(PullSlot::new());
        let slot = resident(PullSlot::new());
        let claim = queue.claim(id, winner, first, target, slot, Slow).unwrap();
        assert!(matches!(
            queue.claim(id, loser, first, target, slot, Slow),
            Err(DeliveryError::Copy(Error::Conflict))
        ));
        assert!(matches!(
            queue.claim(id, loser, second, other, lost, Slow),
            Err(DeliveryError::Copy(Error::Busy))
        ));
        let delivered = queue.receive(claim, Slow).unwrap();
        assert_eq!(delivered, PullOutcome::Delivered);
        let received = first.receipts().bytes_result(target).unwrap().unwrap();
        assert_eq!(received.message, original);
        assert_eq!(received.producer, super::ProducerId::Kernel(push.pend_id()));
        assert!(lost.current().unwrap().is_none());
        assert_eq!(second.receipts().bytes_result(other).unwrap(), None);
        assert_eq!(queue.peek(id, loser, Slow), Ok(QueueObservation::Empty));
        second.receipts().cancel(other).unwrap();
        second.receipts().forget(other).unwrap();
        assert_eq!(claim.recall(), Ok(Some(delivered)));
        claim.forget().unwrap();
        assert_eq!(
            first
                .receipts()
                .bytes_result(target)
                .unwrap()
                .unwrap()
                .as_slice(),
            b"same"
        );
        first.receipts().forget(target).unwrap();
    }
    queue.delete(id, left, Slow).unwrap();
    assert_eq!(queue.advance_close(id, Slow), Ok(CloseProgress::Retired));
    release(&owner, funding.supply, &[push, left, right]);
    funding.finish();
}
