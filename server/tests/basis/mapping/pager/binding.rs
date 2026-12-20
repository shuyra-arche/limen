//! Withdrawal, address reuse and retained blocking duties.
use crate::basis::mapping::{
    Error, SpanPhase,
    address::tests::{published, storage},
    span::tests::settle,
};
use limen_treaty::model::{NestAddress, NestRange};

#[test]
fn span_lookup_and_source_withdrawal_preserve_reservation_identity() {
    published(storage::<3, 0>(), |state, nest| {
        let addr = NestAddress::new;
        let first = NestRange::new(addr(4096), addr(8192)).unwrap();
        let second = NestRange::new(addr(8192), addr(12288)).unwrap();
        let last = NestRange::new(addr(16384), addr(20480)).unwrap();
        let b = state.reserve_span(nest, second, None).unwrap();
        let a = state.reserve_span(nest, first, None).unwrap();
        let c = state.reserve_span(nest, last, None).unwrap();

        assert_eq!(state.span_at(nest, addr(4095)), None);
        assert_eq!(state.span_at(nest, addr(4096)), Some(a));
        assert_eq!(state.span_at(nest, addr(8191)), Some(a));
        assert_eq!(state.span_at(nest, addr(8192)), Some(b));
        assert_eq!(state.span_at(nest, addr(12288)), None);
        assert_eq!(state.span_at(nest, addr(16384)), Some(c));

        let source = crate::utils::identity::treaty::Slot::new(7).unwrap();
        state.bind_source(b, source);
        assert_eq!(state.bound_source(b), Ok(source));
        assert_eq!(state.recoverable_span(b), Ok(true));
        state.close_span(b).unwrap();
        assert_eq!(settle(state, b), Err(Error::Busy));
        state.withdraw_source(b, source);
        assert_eq!(state.bound_source(b), Err(Error::Shut));
        assert_eq!(state.recoverable_span(b), Ok(true));
        assert_eq!(state.span_at(nest, addr(8192)), Some(b));
        settle(state, b).unwrap();

        let replacement = state.reserve_span(nest, second, None).unwrap();
        assert_ne!(replacement, b);
        assert_eq!(state.span_at(nest, addr(8192)), Some(replacement));
        assert_eq!(state.bound_source(replacement), Err(Error::Shut));
        assert_eq!(state.recoverable_span(replacement), Ok(false));
        assert_eq!(state.bound_source(b), Err(Error::Gone));
        // The original Flat can withdraw before the address owner shuts.
        // A vacant binding is insufficient to tell these two cases apart.
        state.bind_source(replacement, source);
        state.withdraw_source(replacement, source);
        assert_eq!(
            state.span_observation(replacement).unwrap().phase,
            SpanPhase::Open
        );
        assert_eq!(state.recoverable_span(replacement), Ok(true));
        assert_eq!(state.bound_source(replacement), Err(Error::Shut));
        assert!(matches!(
            state.placement_source(Some(replacement)),
            Err(Error::Shut)
        ));
        assert!(matches!(state.placement_source(Some(a)), Ok(None)));
        for id in [a, replacement, c] {
            state.close_span(id).unwrap();
            settle(state, id).unwrap();
        }
    });
}

#[test]
fn blocked_retirement_keeps_its_range_and_advances_past_reused_slots() {
    published(storage::<3, 0>(), |state, nest| {
        let range =
            |start, end| NestRange::new(NestAddress::new(start), NestAddress::new(end)).unwrap();
        let left = range(4096, 8192);
        let middle = range(8192, 12288);
        let right = range(12288, 16384);
        // Issue out of address order so a slot cursor would choose a different record.
        let b = state.reserve_span(nest, middle, None).unwrap();
        let a = state.reserve_span(nest, left, None).unwrap();
        let c = state.reserve_span(nest, right, None).unwrap();
        let source = crate::utils::identity::treaty::Slot::new(0).unwrap();
        state.bind_source(a, source);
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
        state.withdraw_source(a, source);
        settle(state, a).unwrap();
        assert_eq!(
            state.next_retiring_span(nest),
            Some((replacement, SpanPhase::Open, middle))
        );
        for id in [replacement, c] {
            state.close_span(id).unwrap();
            settle(state, id).unwrap();
        }
        assert_eq!(state.next_retiring_span(nest), None);
    });
}

#[test]
fn source_withdrawal_does_not_authorize_ordinary_map_before_reissue() {
    use crate::{
        basis::{
            mapping::{
                DeckClose, DeckPermit, DeckPublication,
                address::tests::{storage_with_decks, with_management},
            },
            pend::{HoldingSlot, RootSupply},
        },
        utils::{allocator::fund_pend_pool, identity::treaty::Slot, sync::treaty::TurnMode::Slow},
    };
    use std::boxed::Box;

    let storage = &*storage_with_decks::<1, 1, 1, 0>();
    with_management(storage, |publication| {
        let nest = publication.locator.id();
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
        storage
            .state
            .acquire(|state| {
                let range = NestRange::new(NestAddress::new(4096), NestAddress::new(8192)).unwrap();
                let old = state.reserve_span(nest, range, None).unwrap();
                let at = Slot::new(0).unwrap();
                state.bind_source(old, at);
                assert!(matches!(
                    state.memo_position(deck, Some(old), range, None),
                    Err(Error::Scope)
                ));
                state.withdraw_source(old, at);
                assert_eq!(state.check_map(old, range), Ok(()));
                assert!(matches!(
                    state.memo_position(deck, Some(old), range, None),
                    Err(Error::Scope)
                ));
                assert!(matches!(
                    state.memo_position(deck, None, range, None),
                    Err(Error::Conflict)
                ));
                state.close_span(old).unwrap();
                settle(state, old).unwrap();
                let new = state.reserve_span(nest, range, None).unwrap();
                assert_ne!(old, new);
                assert!(matches!(
                    state.memo_position(deck, Some(old), range, None),
                    Err(Error::Gone)
                ));
                assert!(state.memo_position(deck, Some(new), range, None).is_ok());
                state.close_span(new).unwrap();
                settle(state, new).unwrap();
            })
            .unwrap();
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
