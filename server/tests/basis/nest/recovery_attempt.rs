//! An observation outlives retry but cannot name a replacement request.
use super::*;
use crate::{
    basis::nest::{DeckStorage, LinkStorage, MemoStorage, SpanStorage, ViewStorage},
    utils::sync::local,
};
use std::boxed::Box;

fn publish(recovery: &mut super::super::RecoveryState, attempt: RecoveryAttempt) {
    let key = attempt.request.0;
    let reserved = recovery.requests.reserve().unwrap();
    assert_eq!(reserved.key(), key.local());
    assert!(
        recovery
            .requests
            .publish(
                reserved,
                Request {
                    attempt: attempt.generation,
                    deck: DeckId::at(key.scope(), key.local()),
                    span: key.local(),
                    address: NestAddress::new(4096),
                    access: Rights::READ,
                    delivered: false,
                    result: None,
                    readers: 0,
                    grant: None,
                }
            )
            .is_ok()
    );
}

#[test]
fn retry_keeps_observers_but_rejects_stale_attempts_and_reused_slots() {
    local::supply::<8>();
    let mut nest = NestStorage::new(
        Box::leak(Box::new(SpanStorage::<0>::new())),
        Box::leak(Box::new(MemoStorage::<0>::new())),
        Box::leak(Box::new(ViewStorage::<0>::new())),
        Box::leak(Box::new(DeckStorage::<0>::new())),
        Box::leak(Box::new(LinkStorage::<0>::new())),
    )
    .unwrap();
    nest.track_recovery_requests(Box::leak(Box::new(RecoveryRequests::<1>::new())))
        .unwrap();
    let nest = &*Box::leak(Box::new(nest));
    let parent = NestId::at(nest, Generation::FIRST);
    let slot = Slot::new(0).unwrap();
    let key = Key::new(parent, slot, Generation::FIRST);
    let first = RecoveryAttempt {
        request: RecoveryRequestId(key),
        generation: Generation::FIRST,
    };
    let next = Generation::next(Some(first.generation)).unwrap();
    let second = RecoveryAttempt {
        generation: next,
        ..first
    };
    nest.state
        .acquire(|state| {
            let recovery = &mut state.recovery;
            assert_eq!(recovery.next_request(parent), Ok(first.request));
            publish(recovery, first);
            assert_eq!(recovery.next_request(parent), Err(Error::Capacity));
            // Request and Memo limits are independent even at capacity one.
            assert!(recovery.has_memo_capacity());
            recovery.charge_memo();
            assert!(!recovery.has_memo_capacity());
        })
        .unwrap();
    assert_eq!(
        nest.acknowledge_recovery(first, RecoveryDecision::Waiting),
        Err(Error::State)
    );
    assert_eq!(
        nest.acknowledge_recovery(first, RecoveryDecision::Cancelled),
        Err(Error::State)
    );
    assert_eq!(nest.recovery_decision(first), Ok(RecoveryDecision::Waiting));
    let historical = nest.locate(parent);
    let successor = nest.locate(parent.with_generation(next));
    assert_eq!(historical.observe(), Err(Error::Gone));
    assert_eq!(historical.recovery_request_at(0).unwrap().unwrap().0, first);
    assert!(successor.recovery_request_at(0).unwrap().is_none());
    let foreign = RecoveryAttempt {
        request: RecoveryRequestId(Key::new(successor.id(), slot, Generation::FIRST)),
        ..first
    };
    assert_eq!(nest.recovery_decision(foreign), Err(Error::Gone));
    assert_eq!(
        nest.cancel_recovery(foreign, TurnMode::Slow),
        Err(Error::Gone)
    );
    assert!(matches!(
        historical.recovery_request_at(1),
        Err(Error::Capacity)
    ));
    let mut space = TurnWorkspace::<1>::new();
    let mut plan = space.plan();
    first.plan_observation(&mut plan);
    plan.acquire(TurnMode::Slow, |held| {
        first.retain_observation(held).unwrap();
        let state = held.access(&nest.state).unwrap();
        state.recovery.request_mut(first).unwrap().attempt = second.generation;
        assert!(matches!(
            state.recovery().request_snapshot(first),
            Err(Error::Gone)
        ));
        assert!(matches!(
            state.recovery.request_mut(first),
            Err(Error::Gone)
        ));
        assert_eq!(state.recovery.request(second).unwrap().readers, 1);
    })
    .unwrap();

    assert_eq!(
        nest.cancel_recovery(second, TurnMode::Slow),
        Ok(RecoveryDecision::Cancelled)
    );
    assert_eq!(
        nest.acknowledge_recovery(second, RecoveryDecision::Cancelled),
        Err(Error::Busy)
    );
    assert_eq!(
        nest.cancel_recovery(second, TurnMode::Slow),
        Ok(RecoveryDecision::Cancelled)
    );
    let mut plan = space.plan();
    first.plan_observation(&mut plan);
    plan.acquire(TurnMode::Slow, |held| {
        assert_eq!(first.observe(held), Err(Error::Gone));
        assert_eq!(first.retain_observation(held), Err(Error::Gone));
        assert_eq!(second.observe(held).unwrap().1, RecoveryDecision::Cancelled);
        first.release_observation(held);
        let state = held.access(&nest.state).unwrap();
        assert_eq!(state.recovery.request(second).unwrap().readers, 0);
    })
    .unwrap();
    nest.acknowledge_recovery(second, RecoveryDecision::Cancelled)
        .unwrap();
    assert!(historical.recovery_request_at(0).unwrap().is_none());

    // Reuse advances the original request, not the retried attempt.
    let replacement = RecoveryAttempt {
        request: RecoveryRequestId(Key::new(parent, slot, next)),
        ..first
    };
    nest.state
        .acquire(|state| {
            let recovery = &mut state.recovery;
            assert_eq!(recovery.next_request(parent), Ok(replacement.request));
            assert!(!recovery.has_memo_capacity());
            recovery.release_memo();
            assert!(recovery.has_memo_capacity());
            publish(recovery, replacement);
            assert!(recovery.original_request_mut(first.request).is_none());
        })
        .unwrap();
    assert_eq!(nest.recovery_decision(first), Err(Error::Gone));
    assert_eq!(
        nest.acknowledge_recovery(second, RecoveryDecision::Cancelled),
        Err(Error::Gone)
    );
    nest.cancel_original_request(first.request).unwrap();
    assert_eq!(
        nest.recovery_decision(replacement),
        Ok(RecoveryDecision::Waiting)
    );
}

#[test]
fn exhausted_request_identity_skips_only_its_own_position() {
    let parent = NestId::unused();
    let mut recovery = super::super::RecoveryState::new();
    recovery.requests = Box::leak(Box::new(RecoveryRequests::<2>::new()))
        .table(())
        .unwrap();
    for index in 0..2 {
        recovery.requests.last_issue_at(index);
        let request = recovery.next_request(parent).unwrap();
        assert_eq!(request.0.slot().index(), index);
        assert_eq!(request.0.generation(), Generation::LAST);
        let attempt = RecoveryAttempt {
            request,
            generation: Generation::FIRST,
        };
        publish(&mut recovery, attempt);
        recovery.request_mut(attempt).unwrap().cancel_pending();
        recovery.requests.remove_settled(request.0.local()).unwrap();
        assert!(recovery.original_request(request).is_none());
    }
    assert_eq!(recovery.next_request(parent), Err(Error::Capacity));
}
