use super::*;
use crate::{basis::pend::UseTarget, utils::identity::treaty::Generation};
use metal::model::PhysicalAddress;

fn binding() -> BindingId {
    BindingId(UseTarget::new::<Batch>(
        19,
        Generation::FIRST,
        0usize,
        Generation::FIRST,
    ))
}

#[test]
fn claim_completion_and_worker_return_can_arrive_in_either_order() {
    let first = ClaimId::new(PhysicalAddress::new(64), 3, 1, 7);
    let later = ClaimId::new(PhysicalAddress::new(64), 3, 2, 7);
    for hardware_first in [true, false] {
        let mut delivery = Delivery::EMPTY;
        delivery.claim.accept(first).unwrap();
        delivery.dispatch.queue();
        let batch = delivery.dispatch.take(binding()).unwrap();
        assert_eq!(delivery.claim.accept(later), Err(Error::Pending));
        assert_eq!(delivery.claim.settle(later), Err(Error::Stale));
        delivery.cancel();
        if hardware_first {
            delivery.claim.settle(first).unwrap();
        } else {
            delivery.dispatch.finish(batch, Outcome::Cancelled).unwrap();
        }
        assert!(!delivery.drained());
        if hardware_first {
            delivery.dispatch.finish(batch, Outcome::Cancelled).unwrap();
        } else {
            delivery.claim.settle(first).unwrap();
        }
        assert!(delivery.drained());
        assert_eq!(delivery.claim.accept(first), Err(Error::Stale));
        delivery.claim.accept(later).unwrap();
        assert!(!delivery.drained());
    }
}

#[test]
fn publication_keeps_one_successor_and_recovery_invalidates_the_old_worker() {
    let mut work = Delivery::EMPTY.dispatch;
    work.queue();
    let first = work.take(binding()).unwrap();
    work.queue();
    work.queue();
    assert_eq!(work.take(binding()), Err(Error::Pending));
    work.finish(first, Outcome::Published).unwrap();
    let second = work.take(binding()).unwrap();
    assert_ne!(first, second);
    work.finish(second, Outcome::Retry).unwrap();
    let replacement = work.take(binding()).unwrap();
    assert_ne!(second, replacement);
    assert_eq!(work.finish(second, Outcome::Published), Err(Error::Stale));
    assert_eq!(work.active(), Some(replacement));
    work.queue();
    work.cancel();
    assert_eq!(work.active(), Some(replacement));
    work.finish(replacement, Outcome::Cancelled).unwrap();
    assert_eq!(work.take(binding()), Err(Error::Pending));
}

#[test]
fn exhausted_batch_round_preserves_the_pending_notification() {
    let mut work = Dispatch::Idle(u64::MAX);
    work.queue();
    assert_eq!(work.take(binding()), Err(Error::Exhausted));
    assert_eq!(work, Dispatch::Pending(u64::MAX));
    work.cancel();
    assert_eq!(work, Dispatch::Idle(u64::MAX));
}
