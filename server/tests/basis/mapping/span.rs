//! A local reservation has one admission gate and retains its identity
//! and range through settlement.
use super::{Error, NestId, NestRange, SpanPhase};
use crate::basis::mapping::address::tests::{published, storage};
use crate::utils::identity::treaty::Generation;
use limen_treaty::model::NestAddress;

// These local reservations have no Pend edge. The native owner uses
// the same check before unregistering any actual edge in its Turn.
pub(in crate::basis::mapping) fn settle(
    state: &mut super::State,
    id: super::SpanId,
) -> Result<(), Error> {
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
        let foreign = super::SpanId::at(NestId::unused(), next.local());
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
fn span_slots_keep_local_generations_across_real_nest_republication() {
    let storage = storage::<2, 1>();
    let addr = NestAddress::new;
    let left = NestRange::new(addr(0), addr(4096)).unwrap();
    let right = NestRange::new(addr(4096), addr(8192)).unwrap();
    let original = published(storage, |state, first| {
        let next = first.with_generation(Generation::next(Some(first.generation())).unwrap());
        let original = state.reserve_span(first, left, None).unwrap();
        state.close_span(original).unwrap();
        assert_eq!(state.reserve_span(next, right, None), Err(Error::Gone));
        assert_eq!(state.next_nest(storage), Err(Error::Busy));
        assert_eq!(state.span_at(first, left.start()), Some(original));
        settle(state, original).unwrap();
        original
    });
    published(storage, |state, next| {
        assert_ne!(original.nest(), next);
        let replacement = state.reserve_span(next, left, None).unwrap();
        assert_eq!(original.local().slot(), replacement.local().slot());
        assert_ne!(
            original.local().generation(),
            replacement.local().generation()
        );
        assert_eq!(replacement.nest(), next);
        let foreign = super::SpanId::at(original.nest(), replacement.local());
        assert_eq!(state.close_span(original), Err(Error::Gone));
        assert_eq!(state.close_span(foreign), Err(Error::Gone));
        assert_eq!(
            state.next_retiring_span(next),
            Some((replacement, SpanPhase::Open, left))
        );
        state.close_span(replacement).unwrap();
        settle(state, replacement).unwrap();
    });
}
