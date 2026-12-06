use super::{CloseProgress, Error, Limits, Permit, PullOutcome, PullSlot, QueueStatus, Rights};
use crate::{
    basis::{
        cage::{self, CageStorage},
        pend::{self, DirectSlot},
    },
    cross::copy::{Error as DeliveryError, Queue},
    metal::sync::treaty::TurnMode::Slow,
};
use std::boxed::Box;

fn publish<const N: usize>(
    owner: super::QueueOwner<N, cage::CopyDelivery>,
) -> super::PublishedQueue<N, cage::CopyDelivery> {
    let home = resident(CageStorage::new()).create().unwrap();
    owner
        .publish_in(home.directory(), resident(cage::ObjectSlot::new()), Slow)
        .map_err(|(_, error)| error)
        .unwrap()
}

fn resident<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

#[test]
fn original_fifo_recovers_after_target_close_and_retains_both_results() {
    crate::metal::processor::executor::local::supply::<12>();
    let queue = resident(Queue::<2>::new());
    let wrong = resident(Queue::<2>::new());
    let limits = Limits {
        message_bytes: 4,
        queued_bytes: 6,
    };
    let source = publish(queue.create(limits).unwrap());
    let other = wrong.create(limits).unwrap();
    let id = source.id();
    let producer = resident(DirectSlot::<Permit>::new());
    let consumer = resident(DirectSlot::<Permit>::new());
    let (push, _) = source.issue(Rights::PUSH, producer, Slow).unwrap();
    let (pull, _) = source
        .issue(
            Rights::PULL.union(Rights::PEEK).union(Rights::DELETE),
            consumer,
            Slow,
        )
        .unwrap();
    assert_eq!(queue.delete(id, push, Slow), Err(Error::Scope));
    let first = queue.reserve(id, push, 4, Slow).unwrap();
    assert_eq!(queue.reserve(id, push, 3, Slow), Err(Error::Capacity));
    let second = queue.reserve(id, push, 2, Slow).unwrap();
    let later = queue.publish(second, push, b"CD", Slow).unwrap();
    assert_eq!(queue.peek(id, pull, Slow), Ok(QueueStatus::Waiting));

    let a = resident(CageStorage::new()).create().unwrap();
    let request = resident(PullSlot::new());
    let target = a.reserve_bytes(id, 4).unwrap();
    assert!(matches!(
        queue.claim(id, pull, &a, target, request, Slow),
        Err(DeliveryError::Copy(Error::Busy))
    ));
    let original = queue.publish(first, push, b"ABCD", Slow).unwrap();
    let key = queue.claim(id, pull, &a, target, request, Slow).unwrap();
    assert!(request.current().unwrap() == Some(key));
    assert_eq!(
        wrong.receive(key, Slow),
        Err(DeliveryError::Copy(Error::Gone))
    );
    assert_eq!(queue.peek(id, pull, Slow), Ok(QueueStatus::Claimed));
    a.begin_close().unwrap();
    assert_eq!(
        queue.receive(key, Slow),
        Err(DeliveryError::Cage(cage::Error::Shutting))
    );
    assert_eq!(queue.recover(key, Slow), Ok(PullOutcome::Cancelled));
    assert_eq!(
        queue.peek(id, pull, Slow),
        Ok(QueueStatus::Ready {
            message: original,
            length: 4
        })
    );
    a.receipts().cancel(target).unwrap();
    a.receipts().forget(target).unwrap();
    key.forget().unwrap();

    let b = resident(CageStorage::new()).create().unwrap();
    let foreign = b.reserve_bytes(other.id(), 4).unwrap();
    assert!(matches!(
        queue.claim(id, pull, &b, foreign, request, Slow),
        Err(DeliveryError::Cage(cage::Error::TypeMismatch))
    ));
    let target = b.reserve_bytes(id, 4).unwrap();
    let restored = queue.claim(id, pull, &b, target, request, Slow).unwrap();
    let result = queue.receive(restored, Slow).unwrap();
    assert!(matches!(result, PullOutcome::Delivered(receipt) if receipt.message == original));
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
        Ok(QueueStatus::Ready {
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
}

#[test]
fn pooled_producer_retains_its_original_reservation_and_refunds_the_record() {
    crate::metal::processor::executor::local::supply::<12>();
    let funding = crate::metal::memory::allocator::fund_pend_pool::<Permit>();
    let capacity = funding.records.capacity().unwrap().free;
    let queue = resident(Queue::<1>::new());
    let owner = publish(
        queue
            .create(Limits {
                message_bytes: 4,
                queued_bytes: 4,
            })
            .unwrap(),
    );
    let id = owner.id();
    let receiver = resident(DirectSlot::with_pool(funding.supply));
    let (first, revoker) = owner.issue(Rights::ALL, receiver, Slow).unwrap();
    assert_eq!(funding.records.capacity().unwrap().free, capacity - 1);
    let original = queue.reserve(id, first, 4, Slow).unwrap();
    assert_eq!(queue.advance_producer(id, Slow), Ok(false));
    assert_eq!(queue.peek(id, first, Slow), Ok(QueueStatus::Waiting));

    revoker.revoke().unwrap();
    assert_eq!(
        queue.publish(original, first, b"lost", Slow),
        Err(Error::Pend(pend::Error::Revoked))
    );
    assert_eq!(queue.advance_producer(id, Slow), Ok(true));
    first.release().unwrap();
    receiver.reclaim(first.pend_id(), Slow).unwrap();
    assert_eq!(funding.records.capacity().unwrap().free, capacity);

    let (next, _) = owner.issue(Rights::ALL, receiver, Slow).unwrap();
    assert_ne!(first.pend_id(), next.pend_id());
    let replacement = queue.reserve(id, next, 4, Slow).unwrap();
    assert_eq!(queue.cancel(original, first), Err(Error::Gone));
    let message = queue.publish(replacement, next, b"next", Slow).unwrap();
    assert_eq!(
        queue.peek(id, next, Slow),
        Ok(QueueStatus::Ready { message, length: 4 })
    );
    queue.delete(id, next, Slow).unwrap();
    assert_eq!(queue.advance_close(id, Slow), Ok(CloseProgress::Pending));
    assert_eq!(queue.advance_close(id, Slow), Ok(CloseProgress::Retired));
    next.release().unwrap();
    receiver.reclaim(next.pend_id(), Slow).unwrap();
    assert_eq!(funding.records.capacity().unwrap().free, capacity);
    funding.finish();
}

#[test]
fn revocation_retires_only_the_unpublished_original_production() {
    crate::metal::processor::executor::local::supply::<12>();
    let queue = resident(Queue::<2>::new());
    let owner = publish(
        queue
            .create(Limits {
                message_bytes: 4,
                queued_bytes: 4,
            })
            .unwrap(),
    );
    let id = owner.id();
    let (payload, revoke) = owner
        .issue(Rights::PUSH, resident(DirectSlot::new()), Slow)
        .unwrap();
    let (replacement, _) = owner
        .issue(Rights::PUSH, resident(DirectSlot::new()), Slow)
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
}

#[test]
fn revoked_pull_recovers_the_original_head_without_transferring_its_rights() {
    crate::metal::processor::executor::local::supply::<12>();
    let queue = resident(Queue::<1>::new());
    let owner = publish(
        queue
            .create(Limits {
                message_bytes: 2,
                queued_bytes: 2,
            })
            .unwrap(),
    );
    let id = owner.id();
    let (push, _) = owner
        .issue(Rights::PUSH, resident(DirectSlot::new()), Slow)
        .unwrap();
    let (original, revoke) = owner
        .issue(Rights::PULL, resident(DirectSlot::new()), Slow)
        .unwrap();
    let (next, _) = owner
        .issue(Rights::PULL, resident(DirectSlot::new()), Slow)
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
    revoke.revoke().unwrap();
    assert_eq!(
        queue.receive(key, Slow),
        Err(DeliveryError::Copy(Error::Pend(pend::Error::Revoked)))
    );
    assert_eq!(queue.advance_claim(id, Slow), Ok(true));
    assert_eq!(queue.advance_claim(id, Slow), Ok(false));
    assert_eq!(key.recall(), Ok(Some(PullOutcome::Cancelled)));
    assert_eq!(target.receipts().bytes_result(receive), Ok(None));
    let next_key = queue.claim(id, next, &target, receive, b, Slow).unwrap();
    assert!(
        matches!(queue.receive(next_key, Slow), Ok(PullOutcome::Delivered(receipt)) if receipt.message == message)
    );
    assert_eq!(
        target
            .receipts()
            .bytes_result(receive)
            .unwrap()
            .unwrap()
            .as_slice(),
        b"OK"
    );
}

#[test]
fn closing_queue_keeps_its_identity_until_retirement_then_rejects_old_generation() {
    crate::metal::processor::executor::local::supply::<12>();
    let queue = resident(Queue::<1>::new());
    let limits = Limits {
        message_bytes: 4,
        queued_bytes: 4,
    };
    let owner = publish(queue.create(limits).unwrap());
    let id = owner.id();
    let (permit, _) = owner
        .issue(Rights::ALL, resident(DirectSlot::new()), Slow)
        .unwrap();

    queue.delete(id, permit, Slow).unwrap();
    queue.delete(id, permit, Slow).unwrap();
    assert_eq!(queue.peek(id, permit, Slow), Ok(QueueStatus::Shutting));
    assert_eq!(queue.reserve(id, permit, 4, Slow), Err(Error::Shutting));
    assert!(matches!(queue.create(limits), Err(Error::Conflict)));
    assert_eq!(queue.advance_close(id, Slow), Ok(CloseProgress::Retired));
    assert_eq!(queue.peek(id, permit, Slow), Err(Error::Gone));

    let replacement = publish(queue.create(limits).unwrap());
    assert_ne!(replacement.id(), id);
    assert_eq!(queue.peek(id, permit, Slow), Err(Error::Gone));
    let (current, _) = replacement
        .issue(Rights::ALL, resident(DirectSlot::new()), Slow)
        .unwrap();
    assert_eq!(
        queue.peek(replacement.id(), current, Slow),
        Ok(QueueStatus::Empty)
    );
}

#[test]
fn a_closed_queue_cannot_retire_before_its_last_observation() {
    crate::metal::processor::executor::local::supply::<12>();
    use crate::{
        basis::{
            copy::CopyWaits,
            sign::{Member, Tocks, WaitOutcome, WaitSetId},
        },
        metal::sync::treaty::TurnWorkspace,
    };

    let queue = resident(Queue::<1>::new());
    let waits = CopyWaits::<1>::new();
    let owner = publish(
        queue
            .create(Limits {
                message_bytes: 4,
                queued_bytes: 4,
            })
            .unwrap(),
    );
    let id = owner.id();
    let (delete, _) = owner
        .issue(Rights::DELETE, resident(DirectSlot::new()), Slow)
        .unwrap();
    let mut tocks = Tocks::<_, 1>::new();
    let member = Member {
        wait: tocks.arm(WaitSetId(1), id).unwrap(),
        index: 0,
    };
    let mut workspace = TurnWorkspace::<2>::new();
    let mut plan = workspace.plan();
    queue.plan_observation(&mut plan);
    plan.insert(&waits.links).unwrap();
    let link = plan
        .acquire(Slow, |held| {
            queue.check_observation(held, id, waits.owner()).unwrap();
            let links = held.access(&waits.links).unwrap();
            let link = links.reserve(waits.identity(id), member).unwrap();
            links.publish(link, member, None);
            queue.retain_observation(held, id, waits.owner());
            link
        })
        .unwrap();

    queue.delete(id, delete, Slow).unwrap();
    assert_eq!(queue.advance_close(id, Slow), Ok(CloseProgress::Pending));
    let mut plan = workspace.plan();
    queue.plan_observation(&mut plan);
    plan.insert(&waits.links).unwrap();
    plan.acquire(Slow, |held| {
        assert_eq!(
            queue.observation(held, id, waits.owner()),
            Ok(Some(WaitOutcome::SourceShut))
        );
        held.access(&waits.links).unwrap().retire(link, member);
        queue.release_observation(held, id, waits.owner());
    })
    .unwrap();
    assert_eq!(queue.advance_close(id, Slow), Ok(CloseProgress::Retired));
}

#[test]
fn original_cage_returns_queue_with_pending_producer_and_retained_holding() {
    crate::metal::processor::executor::local::supply::<10>();
    let queue = resident(Queue::<1>::new());
    let limits = Limits {
        message_bytes: 4,
        queued_bytes: 4,
    };
    let home = resident(CageStorage::new()).create().unwrap();
    let slot = resident(cage::ObjectSlot::new());
    let root = resident(DirectSlot::new());
    let spare = resident(DirectSlot::new());
    let private = queue.create(limits).unwrap();
    let id = private.id();
    let closing = resident(CageStorage::new()).create().unwrap();
    closing.begin_close().unwrap();
    let (private, error) = private
        .publish_in(closing.directory(), slot, Slow)
        .err()
        .unwrap();
    assert_eq!(error, Error::Cage(cage::Error::Shutting));
    assert_eq!(private.id(), id);
    let published = private
        .publish_in(home.directory(), slot, Slow)
        .map_err(|(_, error)| error)
        .unwrap();
    let (push, revoker) = published.issue(Rights::PUSH, root, Slow).unwrap();
    home.begin_close().unwrap();
    assert!(matches!(
        published.issue(Rights::PEEK, spare, Slow),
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
    root.reclaim(revoker.pend_id(), Slow).unwrap();
    returned.retire(Slow).unwrap();
}
