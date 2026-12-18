use super::{Generation, Permit, PullOutcome, PullSlot, Queue};
use crate::{
    basis::{
        cage::CageStorage,
        copy::{
            Error, Limits, QueueObservation, Rights,
            tests::{publish, release, resident},
        },
        pend::{HoldingSlot, RootSupply},
    },
    cross::message::Error as DeliveryError,
    utils::sync::treaty::TurnMode::Slow,
};
use core::num::NonZeroU64;

#[test]
fn last_pull_can_replay_and_settle_without_authorizing_another_claim() {
    crate::utils::sync::local::supply::<12>();
    let funding = crate::utils::allocator::fund_pend_pool::<Permit>();
    let queue = resident(Queue::<1>::new());
    let (owner, permit, _) = publish(
        queue
            .create(Limits {
                message_bytes: 2,
                queued_bytes: 2,
            })
            .unwrap(),
        Rights::ALL,
        RootSupply::new(funding.supply, resident(HoldingSlot::new())),
    );
    let id = owner.id();
    let position = queue.reserve(id, permit, 2, Slow).unwrap();
    let message = queue.publish(position, permit, b"OK", Slow).unwrap();
    let receiver = resident(CageStorage::new()).create().unwrap();
    let target = receiver.reserve_bytes(id, 2).unwrap();
    let slot = resident(PullSlot::new());
    let previous = Generation::try_from(NonZeroU64::new(u64::from(u32::MAX) - 1).unwrap()).unwrap();
    slot.0
        .acquire(|record| record.generation = Some(previous))
        .unwrap();

    let key = queue
        .claim(id, permit, &receiver, target, slot, Slow)
        .unwrap();
    assert_eq!(key.0.generation, Generation::LAST);
    assert_eq!(key.forget(), Err(Error::Busy));
    let next = receiver.reserve_bytes(id, 2).unwrap();
    let wrong_destination = || {
        assert!(matches!(
            queue.claim(id, permit, &receiver, next, slot, Slow),
            Err(DeliveryError::Copy(Error::Conflict))
        ));
    };
    wrong_destination();
    assert!(
        queue
            .claim(id, permit, &receiver, target, slot, Slow)
            .unwrap()
            == key
    );
    assert_eq!(queue.recover(key, Slow), Ok(PullOutcome::Cancelled));
    wrong_destination();
    assert!(
        queue
            .claim(id, permit, &receiver, target, slot, Slow)
            .unwrap()
            == key
    );
    assert_eq!(key.recall(), Ok(Some(PullOutcome::Cancelled)));
    key.forget().unwrap();
    assert!(slot.current().unwrap().is_none());
    assert_eq!(key.recall(), Err(Error::Gone));
    receiver.receipts().forget(target).unwrap();
    assert!(matches!(
        queue.claim(id, permit, &receiver, next, slot, Slow),
        Err(DeliveryError::Copy(Error::IdentityExhausted))
    ));
    assert_eq!(receiver.receipts().bytes_result(next), Ok(None));
    assert_eq!(
        queue.peek(id, permit, Slow),
        Ok(QueueObservation::Ready { message, length: 2 })
    );

    let fresh = resident(PullSlot::new());
    let retry = queue
        .claim(id, permit, &receiver, next, fresh, Slow)
        .unwrap();
    assert_eq!(queue.receive(retry, Slow), Ok(PullOutcome::Delivered));
    assert!(
        queue
            .claim(id, permit, &receiver, next, fresh, Slow)
            .unwrap()
            == retry
    );
    retry.forget().unwrap();
    receiver.receipts().forget(next).unwrap();
    release(&owner, funding.supply, &[permit]);
    funding.finish();
}
