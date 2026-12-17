//! Compact endpoint keys still resolve to one exact original relation.
use super::{Error, MemoId, NestId, ViewId};
use crate::{
    basis::nest::{DeckId, ProtectCompletion, ProtectId, ProtectOutcome, ViewStorage},
    utils::{
        identity::treaty::{Generation, Key, Slot},
        sync::{
            local,
            treaty::{TurnMode, TurnWorkspace},
        },
    },
};
use std::boxed::Box;

fn view() -> ViewId {
    let nest = NestId {
        scope: 1,
        generation: Generation::FIRST,
    };
    let successor = NestId {
        generation: Generation::next(Some(nest.generation)).unwrap(),
        ..nest
    };
    let position = Key::new((), Slot::new(0).unwrap(), Generation::FIRST);
    let deck = DeckId::at(nest, position);
    let views = Box::leak(Box::new(ViewStorage::<1>::new()))
        .table(())
        .unwrap();
    let memo = MemoId(position.in_scope(nest));
    assert_eq!(
        ViewId::prepare(&views, memo, DeckId::at(successor, position)),
        Err(Error::Scope)
    );
    let id = ViewId::prepare(&views, memo, deck).unwrap();
    assert_eq!(id.memo(), memo);
    assert_eq!(id.deck(), deck);
    id
}

#[test]
fn completion_preserves_only_the_exact_original_projection_and_revision() {
    local::supply::<8>();
    let first = ProtectId {
        view: view(),
        revision: 2,
    };
    let next = ProtectId {
        revision: 3,
        ..first
    };
    let position = ProtectCompletion::new();
    let mut work = TurnWorkspace::<1>::new();
    let mut plan = work.plan();
    position.plan(&mut plan);
    plan.acquire(TurnMode::Slow, |held| {
        position.attach(held, first, ()).unwrap();
        assert_eq!(position.attach(held, next, ()), Err(Error::Busy));
        assert_eq!(position.pending(held, next), Err(Error::State));
    })
    .unwrap();
    assert_eq!(position.observe(first), Ok(None));
    assert_eq!(position.observe(next), Err(Error::Gone));
    let result = ProtectOutcome::Withdrawn(first);
    let mut plan = work.plan();
    position.plan(&mut plan);
    plan.acquire(TurnMode::Slow, |held| position.complete(held, result))
        .unwrap();
    assert_eq!(position.observe(next), Err(Error::Gone));
    assert_eq!(
        position.acknowledge(ProtectOutcome::Applied(first)),
        Err(Error::Gone)
    );
    assert_eq!(position.observe(first), Ok(Some(result)));
    position.acknowledge(result).unwrap();
    assert_eq!(position.observe(first), Err(Error::Gone));
}

#[test]
fn a_retained_interval_cannot_gain_lose_or_exchange_its_parent() {
    use crate::basis::nest::address::tests::{published, storage};
    use limen_treaty::model::{NestAddress, NestRange};

    // Check every pair of nonempty half-open intervals over seven
    // endpoints. Only the logical address index is exercised here. This
    // is the last-unlink state, with no native View or grant fabricated.
    let intervals = || (0..6).flat_map(|start| (start + 1..=6).map(move |end| (start, end)));
    let range = |a, b| NestRange::new(NestAddress::new(a), NestAddress::new(b)).unwrap();
    published(storage::<3, 1>(), |state, nest| {
        for (a, b) in intervals() {
            let reserved = range(a, b);
            for (x, y) in intervals() {
                let interval = range(x, y);
                let span = state.reserve_span(nest, reserved, None).unwrap();
                let inside = a <= x && y <= b;
                let outside = b <= x || y <= a;
                let bound = state.check_placement(nest, Some(span), interval);
                let plain = state.check_placement(nest, None, interval);
                assert_eq!(bound, if inside { Ok(()) } else { Err(Error::Scope) });
                assert_eq!(
                    plain,
                    if outside {
                        Ok(())
                    } else {
                        Err(Error::Conflict)
                    }
                );
                if !inside && !outside {
                    state.close_span(span).unwrap();
                    state.spans.remove(state.removable_span(span).unwrap());
                    continue;
                }

                let id = MemoId(state.next_region(nest, state.memos.records()).unwrap());
                let position = state.memos.position(interval).unwrap();
                state.memos.publish(
                    state.local_region(id.0).unwrap(),
                    position,
                    super::Memo {
                        views: super::Members::new(),
                        gate: super::ProjectGate::new(),
                        byte_start: metal::model::ByteOffset::new(17),
                        range: interval,
                        retirement: None,
                    },
                );
                let expected = inside.then_some(span);
                assert_eq!(state.memo(id).unwrap().placement(state), expected);
                state.close_span(span).unwrap();
                assert_eq!(state.memo(id).unwrap().placement(state), expected);
                assert_eq!(state.check_map(span, interval), Err(Error::Shut));
                if inside {
                    assert_eq!(state.removable_span(span), Err(Error::Busy));
                } else {
                    state.spans.remove(state.removable_span(span).unwrap());
                    assert_eq!(
                        state.reserve_span(nest, interval, None),
                        Err(Error::Conflict)
                    );
                    let next = state.reserve_span(nest, reserved, None).unwrap();
                    assert_ne!(span, next);
                    assert_eq!(state.memo(id).unwrap().placement(state), None);
                    state.close_span(next).unwrap();
                    state.spans.remove(state.removable_span(next).unwrap());
                }
                state.settle_memo(id);
                assert!(matches!(state.memo(id), Err(Error::Gone)));
                if inside {
                    state.spans.remove(state.removable_span(span).unwrap());
                }
                let next = state.reserve_span(nest, interval, None).unwrap();
                assert_eq!(state.span_at(interval.start()), Some(next));
                assert_eq!(state.check_map(span, interval), Err(Error::Gone));
                state.close_span(next).unwrap();
                state.spans.remove(state.removable_span(next).unwrap());
            }
        }
    });
}

#[test]
fn supplied_capacity_cannot_import_a_fabricated_exclusion() {
    use crate::basis::nest::{Exclusion, PierId, QualificationId, address::tests::storage};
    use core::num::NonZeroUsize;
    use limen_treaty::model::{NestAddress, NestRange};
    let nest = storage::<0, 0>();
    let duty = Exclusion {
        view: view(),
        source: PierId {
            qualification: QualificationId(NonZeroUsize::MIN),
            slot: NonZeroUsize::MIN,
        },
        range: NestRange::new(NestAddress::new(0), NestAddress::new(4096)).unwrap(),
    };
    assert_eq!(nest.track_exclusions(&mut []), Err(Error::Capacity));
    assert_eq!(
        nest.track_exclusions(Box::leak(Box::new([None, Some(duty)]))),
        Err(Error::State)
    );
    assert_eq!(
        nest.track_exclusions(Box::leak(Box::new([None; 2]))),
        Ok(())
    );
    assert_eq!(
        nest.track_exclusions(Box::leak(Box::new([None]))),
        Err(Error::State)
    );
    let state = nest.state.get_mut();
    assert!(!state.has_exclusions());
    assert_eq!(state.vacant_exclusion(), Ok(0));
}
