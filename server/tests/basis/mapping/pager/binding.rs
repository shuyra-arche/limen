//! Withdrawal, address reuse and retained blocking duties.
use crate::basis::mapping::{DeckId, Error, SpanId, SpanPhase, span::tests::settle};
use crate::{
    basis::{
        hold::{RecoveryHolding, RecoveryWindow},
        mapping::{
            DeckClose, DeckPermit, DeckPublication, NestReserve,
            address::{storage_with_turns, with_management},
            pager::RecoveryStorage,
        },
        material::Rights,
        pend::{self, HoldingAccess, HoldingSlot, RootSupply},
    },
    utils::{
        allocator::fund_pend_pool,
        sync::treaty::{TurnMode::Slow, TurnWorkspace},
    },
};
use limen_treaty::model::{NestAddress, NestRange};
use metal::memory::mmu::treaty::Privilege;
use std::boxed::Box;

#[test]
fn span_lookup_and_source_withdrawal_preserve_reservation_identity() {
    with_sources(|deck, reserve| {
        let nest = deck.nest();
        let addr = NestAddress::new;
        let first = NestRange::new(addr(4096), addr(8192)).unwrap();
        let second = NestRange::new(addr(8192), addr(12288)).unwrap();
        let last = NestRange::new(addr(16384), addr(20480)).unwrap();

        let (b, _) = publish(deck, reserve, second);
        let (a, c) = deck
            .state()
            .acquire(|state| {
                let a = state.reserve_span(nest, first, None).unwrap();
                let c = state.reserve_span(nest, last, None).unwrap();

                assert_eq!(state.span_at(nest, addr(4095)), None);
                assert_eq!(state.span_at(nest, addr(4096)), Some(a));
                assert_eq!(state.span_at(nest, addr(8191)), Some(a));
                assert_eq!(state.span_at(nest, addr(8192)), Some(b));
                assert_eq!(state.span_at(nest, addr(12288)), None);
                assert_eq!(state.span_at(nest, addr(16384)), Some(c));

                assert!(state.has_recovery_source(b));
                state.close_span(b).unwrap();
                (a, c)
            })
            .unwrap();
        assert_eq!(finish(b), Err(Error::Busy));
        b.settle_source(None, Slow).unwrap();
        deck.state()
            .acquire(|state| {
                assert!(!state.has_recovery_source(b));
                assert_eq!(state.span_at(nest, addr(8192)), Some(b));
            })
            .unwrap();
        finish(b).unwrap();
        deck.state()
            .acquire(|state| {
                let replacement = state.reserve_span(nest, second, None).unwrap();
                assert_ne!(replacement, b);
                assert_eq!(state.span_at(nest, addr(8192)), Some(replacement));

                assert_eq!(state.recovery_position(b), Err(Error::Gone));
                assert!(matches!(
                    state.placement_source(Some(replacement)),
                    Ok(None)
                ));
                for id in [a, replacement, c] {
                    state.close_span(id).unwrap();
                    settle(state, id).unwrap();
                }
            })
            .unwrap();
    });
}

#[test]
fn blocked_retirement_keeps_its_range_and_advances_past_reused_slots() {
    with_sources(|deck, reserve| {
        let nest = deck.nest();
        let range =
            |start, end| NestRange::new(NestAddress::new(start), NestAddress::new(end)).unwrap();
        let left = range(4096, 8192);
        let middle = range(8192, 12288);
        let right = range(12288, 16384);
        // Issue out of address order so a slot cursor would choose a different record.

        let b = deck
            .state()
            .acquire(|state| state.reserve_span(nest, middle, None))
            .unwrap()
            .unwrap();
        let (a, _) = publish(deck, reserve, left);
        let (c, replacement) = deck
            .state()
            .acquire(|state| {
                let c = state.reserve_span(nest, right, None).unwrap();
                state.close_span(a).unwrap();
                assert_eq!(
                    state.next_retiring_span(nest),
                    Some((a, SpanPhase::Shutting, left))
                );
                assert_eq!(settle(state, a), Err(Error::Busy));
                assert_eq!(state.reserve_span(nest, left, None), Err(Error::Conflict));
                assert_eq!(
                    state.next_retiring_span(nest),
                    Some((b, SpanPhase::Open, middle))
                );
                state.close_span(b).unwrap();
                settle(state, b).unwrap();
                let replacement = state.reserve_span(nest, middle, None).unwrap();
                assert_ne!(b, replacement);
                assert_eq!(state.close_span(b), Err(Error::Gone));
                assert_eq!(
                    state.next_retiring_span(nest),
                    Some((c, SpanPhase::Open, right))
                );
                assert_eq!(
                    state.next_retiring_span(nest),
                    Some((a, SpanPhase::Shutting, left))
                );

                (c, replacement)
            })
            .unwrap();
        a.settle_source(None, Slow).unwrap();
        finish(a).unwrap();
        deck.state()
            .acquire(|state| {
                assert_eq!(
                    state.next_retiring_span(nest),
                    Some((replacement, SpanPhase::Open, middle))
                );
                for id in [replacement, c] {
                    state.close_span(id).unwrap();
                    settle(state, id).unwrap();
                }
                assert_eq!(state.next_retiring_span(nest), None);
            })
            .unwrap();
    });
}

#[test]
fn source_withdrawal_does_not_authorize_ordinary_map_before_reissue() {
    with_sources(|deck, reserve| {
        let nest = deck.nest();
        let storage = deck.owner();
        let window = |a, b| NestRange::new(NestAddress::new(a), NestAddress::new(b)).unwrap();
        let range = window(4096, 8192);
        let (old, select) = publish(deck, reserve, range);
        storage
            .state
            .acquire(|state| {
                assert!(state.has_recovery_source(old));
                assert!(matches!(
                    state.memo_position(deck, Some(old), range, None),
                    Err(Error::Scope)
                ));
            })
            .unwrap();
        assert_eq!(old.settle_source(None, Slow), Err(Error::Busy));
        select.release().unwrap();
        old.settle_source(None, Slow).unwrap();

        let check_withdrawn = || {
            storage
                .state
                .acquire(|state| {
                    assert_eq!(state.span_observation(old).unwrap().phase, SpanPhase::Open);
                    assert_eq!(state.check_map(old, range), Ok(()));
                    assert!(matches!(
                        state.placement_source(Some(old)),
                        Err(Error::Shut)
                    ));
                    assert!(matches!(
                        state.memo_position(deck, Some(old), range, None),
                        Err(Error::Scope)
                    ));
                    assert!(matches!(
                        state.memo_position(deck, None, range, None),
                        Err(Error::Conflict)
                    ));
                })
                .unwrap()
        };
        check_withdrawn();
        // The only source position now belongs to a different, live Span.
        let (peer, _) = publish(deck, reserve, window(8192, 12288));
        check_withdrawn();
        assert_eq!(old.settle_source(None, Slow), Err(Error::Gone));
        storage.begin_release_span(old).unwrap();
        finish(old).unwrap();
        storage
            .state
            .acquire(|state| {
                let new = state.reserve_span(nest, range, None).unwrap();
                assert_ne!(old, new);
                assert!(matches!(
                    state.memo_position(deck, Some(old), range, None),
                    Err(Error::Gone)
                ));
                assert!(state.memo_position(deck, Some(new), range, None).is_ok());
                assert!(state.has_recovery_source(peer));
                state.close_span(new).unwrap();
                settle(state, new).unwrap();
            })
            .unwrap();
        storage.begin_release_span(peer).unwrap();
        assert_eq!(finish(peer), Err(Error::Busy));
        peer.settle_source(None, Slow).unwrap();
        finish(peer).unwrap();
    });
}

fn with_sources(test: impl FnOnce(DeckId, HoldingAccess<NestReserve>)) {
    let storage =
        storage_with_turns::<3, 1, 1, 0, { crate::basis::hold::RECOVERY_ROLE_COUNT + 9 }>();
    storage
        .track_recovery_sources(Box::leak(Box::new(RecoveryStorage::<1>::new())))
        .unwrap();
    let storage = &*storage;
    with_management(storage, |publication| {
        let funding = fund_pend_pool::<DeckPermit>();
        let close = Box::leak(Box::new(DeckClose::new()));
        let root = Box::leak(Box::new(HoldingSlot::new()));
        let (deck, grant, _) = storage
            .create_empty_deck(
                publication.management,
                DeckPublication::new(RootSupply::new(funding.supply, root), close),
                Slow,
            )
            .unwrap();
        let window = |a, b| NestRange::new(NestAddress::new(a), NestAddress::new(b)).unwrap();
        let pool = fund_pend_pool::<NestReserve>();
        let supply = RootSupply::new(pool.supply, Box::leak(Box::new(HoldingSlot::new())));
        let mut space = TurnWorkspace::<5>::new();
        let mut plan = space.plan();
        plan.insert(deck.state()).unwrap();
        storage.plan_origin(&mut plan).unwrap();
        supply.plan(&mut plan);
        let (reserve, _) = plan
            .acquire(Slow, |held| {
                NestReserve::publish(deck, held, supply, window(4096, 12288))
            })
            .unwrap()
            .unwrap();
        test(deck, reserve);
        reserve.release().unwrap();
        pool.root(&publication.object, reserve.pend_id())
            .reclaim(Slow)
            .unwrap();
        pool.finish();
        close.shut(storage, deck, Slow).unwrap();
        storage.retire_empty_deck(deck).unwrap();
        close.acknowledge(storage, deck, Slow).unwrap();
        grant.release().unwrap();
        funding
            .root(&publication.object, grant.pend_id())
            .reclaim(Slow)
            .unwrap();
        funding.finish();
    });
}

fn publish(
    deck: DeckId,
    reserve: HoldingAccess<NestReserve>,
    range: NestRange,
) -> (SpanId, RecoveryHolding) {
    let (source, select) = RecoveryWindow::sample_with_select();
    let mut space = TurnWorkspace::<{ 1 + RecoveryWindow::TURNS + pend::HOLDING_TURNS }>::new();
    let mut pins = [const { None }; RecoveryWindow::PINS + pend::HOLDING_PINS];
    let mut plan = space.plan_with_pins(&mut pins);
    plan.insert(deck.state()).unwrap();
    reserve.plan(&mut plan).unwrap();
    source.plan(&mut plan).unwrap();
    let span = plan
        .acquire(Slow, |held| {
            deck.reserve_recoverable_span_held(
                held,
                range,
                reserve,
                source,
                Rights::READ,
                Privilege::Kernel,
            )
        })
        .unwrap()
        .unwrap();
    (span, select)
}

fn finish(id: SpanId) -> Result<(), Error> {
    let storage = id.nest().storage();
    let original = storage
        .state
        .acquire(|state| state.span_authorization(id))
        .unwrap()
        .unwrap()
        .unwrap();
    let mut space = TurnWorkspace::<3>::new();
    let mut pins = [None];
    let mut plan = space.plan_with_pins(&mut pins);
    plan.insert(&storage.state).unwrap();
    original.plan_retirement(&mut plan).unwrap();
    plan.acquire(Slow, |held| {
        storage
            .locate(id.nest())
            .settle_span(held, id, Some(original))
    })
    .unwrap()
}
