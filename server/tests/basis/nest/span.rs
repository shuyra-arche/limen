//! A local reservation has one admission gate and retains its identity
//! and range through settlement.
use super::{Error, NestId, NestRange, SpanPhase};
use crate::basis::nest::address::tests::{published, storage};
use crate::utils::identity::treaty::Generation;
use limen_treaty::model::NestAddress;

// These local reservations have no Pend edge. The native owner uses
// the same check before unregistering any actual edge in its Turn.
fn settle(state: &mut super::State, id: super::SpanId) -> Result<(), Error> {
    let key = state.removable_span(id)?;
    assert!(state.span_authorization(id)?.is_none());
    state.spans.remove(key);
    Ok(())
}

#[test]
fn span_shutdown_does_not_release_the_reserved_range() {
    published(storage::<1, 0>(), |state, nest| {
        let range = NestRange::new(NestAddress::new(4096), NestAddress::new(8192)).unwrap();
        let id = state.reserve_span(nest, range, None).unwrap();

        assert_eq!(state.span_observation(id).unwrap().phase, SpanPhase::Open);
        assert_eq!(state.check_map(id, range), Ok(()));
        assert_eq!(settle(state, id), Err(Error::State));

        state.close_span(id).unwrap();
        state.close_span(id).unwrap();
        assert_eq!(
            state.span_observation(id).unwrap().phase,
            SpanPhase::Shutting
        );
        assert_eq!(state.check_map(id, range), Err(Error::Shut));
        assert_eq!(state.reserve_span(nest, range, None), Err(Error::Conflict));

        settle(state, id).unwrap();
        assert_eq!(state.span_observation(id), Err(Error::Gone));

        let next = state.reserve_span(nest, range, None).unwrap();
        assert_ne!(next, id);
        let read = &*state;
        let foreign = super::SpanId(crate::utils::identity::treaty::Key::new(
            NestId {
                scope: nest.scope ^ 1,
                ..nest
            },
            next.0.slot(),
            next.0.generation(),
        ));
        for stale in [id, foreign] {
            assert_eq!(read.span_observation(stale), Err(Error::Gone));
            assert!(matches!(read.span_authorization(stale), Err(Error::Gone)));
            assert_eq!(read.check_map(stale, range), Err(Error::Gone));
        }
        assert_eq!(read.span_observation(next).unwrap().phase, SpanPhase::Open);
        assert_eq!(state.close_span(id), Err(Error::Gone));
        assert_eq!(state.check_map(next, range), Ok(()));
        state.close_span(next).unwrap();
        settle(state, next).unwrap();
        assert!(state.spans.is_empty());
    });
}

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

        assert_eq!(state.span_at(addr(4095)), None);
        assert_eq!(state.span_at(addr(4096)), Some(a));
        assert_eq!(state.span_at(addr(8191)), Some(a));
        assert_eq!(state.span_at(addr(8192)), Some(b));
        assert_eq!(state.span_at(addr(12288)), None);
        assert_eq!(state.span_at(addr(16384)), Some(c));

        let source = crate::utils::identity::treaty::Slot::new(7).unwrap();
        state.bind_source(b, source);
        assert_eq!(state.bound_source(b), Ok(source));
        assert_eq!(state.recoverable_span(b), Ok(true));
        state.close_span(b).unwrap();
        assert_eq!(settle(state, b), Err(Error::Busy));
        state.withdraw_source(b, source);
        assert_eq!(state.bound_source(b), Err(Error::Shut));
        assert_eq!(state.recoverable_span(b), Ok(true));
        assert_eq!(state.span_at(addr(8192)), Some(b));
        settle(state, b).unwrap();

        let replacement = state.reserve_span(nest, second, None).unwrap();
        assert_ne!(replacement, b);
        assert_eq!(state.span_at(addr(8192)), Some(replacement));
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
fn guard_occupies_the_span_but_never_authorizes_a_leaf() {
    published(storage::<2, 0>(), |state, nest| {
        let range = |a, b| NestRange::new(NestAddress::new(a), NestAddress::new(b)).unwrap();
        let whole = range(4096, 24576);
        let id = state
            .reserve_span(nest, whole, Some(NestAddress::new(8192)))
            .unwrap();
        assert_eq!(state.check_map(id, whole), Err(Error::Scope));
        assert_eq!(state.check_map(id, range(4096, 8192)), Err(Error::Scope));
        assert_eq!(state.check_map(id, range(8192, 24576)), Ok(()));
        assert_eq!(
            state.reserve_span(nest, range(4096, 8192), None),
            Err(Error::Conflict)
        );
        state.close_span(id).unwrap();
        assert_eq!(state.spans.conflict(whole), Some(whole));
        settle(state, id).unwrap();
        assert_eq!(state.spans.conflict(whole), None);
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
            state.next_retiring_span(),
            Some((a, SpanPhase::Shutting, left))
        );
        assert_eq!(settle(state, a), Err(Error::Busy));
        assert_eq!(state.reserve_span(nest, left, None), Err(Error::Conflict));
        assert_eq!(
            state.next_retiring_span(),
            Some((b, SpanPhase::Open, middle))
        );
        state.close_span(b).unwrap();
        settle(state, b).unwrap();
        let replacement = state.reserve_span(nest, middle, None).unwrap();
        assert_ne!(b, replacement);
        assert_eq!(state.close_span(b), Err(Error::Gone));
        assert_eq!(
            state.next_retiring_span(),
            Some((c, SpanPhase::Open, right))
        );
        assert_eq!(
            state.next_retiring_span(),
            Some((a, SpanPhase::Shutting, left))
        );
        state.withdraw_source(a, source);
        settle(state, a).unwrap();
        assert_eq!(
            state.next_retiring_span(),
            Some((replacement, SpanPhase::Open, middle))
        );
        for id in [replacement, c] {
            state.close_span(id).unwrap();
            settle(state, id).unwrap();
        }
        assert_eq!(state.next_retiring_span(), None);
    });
}

#[test]
fn span_slots_keep_local_generations_across_real_nest_republication() {
    let storage = storage::<2, 1>();
    let addr = NestAddress::new;
    let left = NestRange::new(addr(0), addr(4096)).unwrap();
    let right = NestRange::new(addr(4096), addr(8192)).unwrap();
    let original = published(storage, |state, first| {
        let next = NestId {
            generation: Generation::next(Some(first.generation)).unwrap(),
            ..first
        };
        let original = state.reserve_span(first, left, None).unwrap();
        state.close_span(original).unwrap();
        assert_eq!(state.reserve_span(next, right, None), Err(Error::Gone));
        assert_eq!(state.next_nest(storage), Err(Error::Busy));
        assert_eq!(state.span_at(left.start()), Some(original));
        settle(state, original).unwrap();
        original
    });
    published(storage, |state, next| {
        assert_ne!(original.0.scope(), next);
        let replacement = state.reserve_span(next, left, None).unwrap();
        assert_eq!(original.0.slot(), replacement.0.slot());
        assert_ne!(original.0.generation(), replacement.0.generation());
        assert_eq!(replacement.0.scope(), next);
        let foreign = super::SpanId(crate::utils::identity::treaty::Key::new(
            original.0.scope(),
            replacement.0.slot(),
            replacement.0.generation(),
        ));
        assert_eq!(state.close_span(original), Err(Error::Gone));
        assert_eq!(state.close_span(foreign), Err(Error::Gone));
        assert_eq!(
            state.next_retiring_span(),
            Some((replacement, SpanPhase::Open, left))
        );
        state.close_span(replacement).unwrap();
        settle(state, replacement).unwrap();
    });
}
