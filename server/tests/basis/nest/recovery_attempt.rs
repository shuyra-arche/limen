//! An observation outlives retry but cannot name a replacement request.
use super::*;
use crate::{
    basis::nest::{DeckStorage, LinkStorage, MemoStorage, SpanStorage, ViewStorage},
    utils::sync::local,
};
use std::boxed::Box;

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
    let parent = NestId {
        scope: 1,
        generation: Generation::FIRST,
    };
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
    let make = |attempt| Request {
        attempt,
        terms: RecoveryAddress {
            deck: DeckId::at(parent, Key::new((), slot, Generation::FIRST)),
            span: SpanId(key),
            address: NestAddress::new(4096),
            access: Rights::READ,
        },
        delivered: false,
        decision: RecoveryDecision::Waiting,
        grant: None,
        observers: 0,
    };
    let entry = &mut nest.state.get_mut().recovery.requests[0];
    entry.current = Some(make(first));
    entry.generation = Some(first.request.0.generation());
    let historical = nest.locate(parent);
    let successor = nest.locate(NestId {
        generation: next,
        ..parent
    });
    assert_eq!(historical.observe(), Err(Error::Gone));
    assert_eq!(historical.recovery_request_at(0).unwrap().unwrap().0, first);
    assert!(successor.recovery_request_at(0).unwrap().is_none());
    assert!(matches!(
        historical.recovery_request_at(1),
        Err(Error::Capacity)
    ));
    let mut space = TurnWorkspace::<1>::new();
    let mut plan = space.plan();
    plan.insert(&nest.state).unwrap();
    plan.acquire(TurnMode::Slow, |held| {
        nest.retain_recovery_observation(held, first).unwrap();
        let state = held.access(&nest.state).unwrap();
        state.recovery.request_mut(first).unwrap().attempt = second;
        assert!(matches!(
            state.recovery().request_snapshot(first),
            Err(Error::Gone)
        ));
        assert!(matches!(
            state.recovery.request_mut(first),
            Err(Error::Gone)
        ));
        assert_eq!(
            state.recovery().request_snapshot(second).unwrap().observers,
            1
        );
        nest.release_recovery_observation(held, first);
        let state = held.access(&nest.state).unwrap();
        assert_eq!(
            state.recovery().request_snapshot(second).unwrap().observers,
            0
        );
        let replacement = RecoveryAttempt {
            request: RecoveryRequestId(Key::new(parent, slot, next)),
            ..first
        };
        let entry = &mut state.recovery.requests[0];
        entry.generation = Some(next);
        entry.current = Some(make(replacement));
        assert!(matches!(
            state.recovery().request_snapshot(first),
            Err(Error::Gone)
        ));
        assert!(matches!(
            state.recovery.original_request_mut(first.request),
            Err(Error::Gone)
        ));
        assert_eq!(
            state
                .recovery()
                .request_snapshot(replacement)
                .unwrap()
                .attempt,
            replacement
        );
    })
    .unwrap();
}
