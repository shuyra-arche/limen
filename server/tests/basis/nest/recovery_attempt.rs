//! An observation outlives retry but cannot name a replacement request.
use super::*;
use crate::{
    basis::{
        nest::{
            DeckClose, DeckPublication,
            address::tests::{storage_with_decks, with_management},
        },
        pend::{HoldingSlot, RootSupply},
    },
    utils::allocator::fund_pend_pool,
};
use std::boxed::Box;

fn request(
    deck: DeckId,
    registration: Use<(RegisteredUse, Option<PublicationResult>), PublicationResult>,
) -> Request {
    Request {
        attempt: Generation::FIRST,
        deck,
        span: deck.directory_position(),
        address: NestAddress::new(4096),
        access: Rights::READ,
        delivered: false,
        readers: 0,
        registration,
    }
}

// This is a position and reader test, not recovery admission to a native
// mapping. Use a real Deck grant and an exact Pend edge for every waiting
// request. Native tests also check RECOVER, Span and source permissions.
fn publish(
    nest: &NestStorage,
    deck: DeckId,
    grant: HoldingAccess<DeckPermit>,
    attempt: RecoveryAttempt,
) {
    let mut space = TurnWorkspace::<{ HOLDING_TURNS + 1 }>::new();
    let mut pins = [const { None }; pend::HOLDING_PINS];
    let mut plan = space.plan_with_pins(&mut pins);
    plan.insert(&nest.state).unwrap();
    grant.plan(&mut plan).unwrap();
    plan.acquire(TurnMode::Slow, |held| {
        let key = attempt.request.0;
        assert_eq!(key.scope(), deck.nest());
        assert_eq!(attempt.generation, Generation::FIRST);
        assert_eq!(
            held.access(&nest.state)
                .unwrap()
                .recovery
                .next_request(deck.nest()),
            Ok(attempt.request)
        );
        let target = NestId::use_target::<RecoveryRequestId>(key);
        let edge = grant.prepare_use(held, target).unwrap().publish(held);
        held.access(&nest.state)
            .unwrap()
            .recovery
            .requests
            .publish_next(key.local(), request(deck, Use::Pending((edge, None))));
    })
    .unwrap();
}

#[test]
fn retry_keeps_observers_but_rejects_stale_attempts_and_reused_slots() {
    let nest = storage_with_decks::<0, 0, 1, 0>();
    nest.track_recovery_requests(Box::leak(Box::new(RecoveryRequests::<1>::new())))
        .unwrap();
    let nest = &*nest;
    let replacement = with_management(nest, |publication| {
        let parent = publication.locator.id();
        let funding = fund_pend_pool::<DeckPermit>();
        let close = Box::leak(Box::new(DeckClose::new()));
        let root = Box::leak(Box::new(HoldingSlot::new()));
        let (deck, grant, _) = nest
            .create_empty_deck(
                publication.management,
                DeckPublication::new(RootSupply::new(funding.supply, root), close),
                TurnMode::Slow,
            )
            .unwrap();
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
        publish(nest, deck, grant, first);
        nest.state
            .acquire(|state| {
                let recovery = &mut state.recovery;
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
        assert!(historical.observe().is_ok());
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
                assert!(recovery.original_request_mut(first.request).is_none());
            })
            .unwrap();
        publish(nest, deck, grant, replacement);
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
        // A trusted cancellation keeps its registration until the real exit.
        nest.state
            .acquire(|state| {
                let r = state.recovery.request_mut(replacement).unwrap();
                let registered = r.grant_locator().unwrap();
                r.cancel_pending();
                assert!(r.grant_locator() == Some(registered));
                assert_eq!(r.decision(), RecoveryDecision::Cancelled);
            })
            .unwrap();
        assert_eq!(
            nest.cancel_recovery(replacement, TurnMode::Slow),
            Ok(RecoveryDecision::Cancelled)
        );
        nest.state
            .acquire(|state| {
                assert!(
                    state
                        .recovery
                        .request(replacement)
                        .unwrap()
                        .grant_locator()
                        .is_none()
                );
            })
            .unwrap();
        close.shut(nest, deck, TurnMode::Slow).unwrap();
        nest.retire_empty_deck(deck).unwrap();
        close.acknowledge(nest, deck, TurnMode::Slow).unwrap();
        grant.release().unwrap();
        funding
            .root(&publication.object, grant.pend_id())
            .reclaim(TurnMode::Slow)
            .unwrap();
        funding.finish();
        replacement
    });
    let historical = nest.locate(replacement.nest());
    assert_eq!(historical.observe(), Err(Error::Gone));
    let (id, _, result) = historical.recovery_request_at(0).unwrap().unwrap();
    assert_eq!((id, result), (replacement, RecoveryDecision::Cancelled));
    nest.acknowledge_recovery(replacement, result).unwrap();
    assert!(historical.recovery_request_at(0).unwrap().is_none());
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
        recovery.requests.publish_next(
            request.0.local(),
            self::request(DeckId::at(parent, request.0.local()), Use::Ready(Err(()))),
        );
        assert_eq!(
            recovery.request(attempt).unwrap().decision(),
            RecoveryDecision::Cancelled
        );
        recovery.requests.remove_settled(request.0.local()).unwrap();
        assert!(recovery.original_request(request).is_none());
    }
    assert_eq!(recovery.next_request(parent), Err(Error::Capacity));
}
