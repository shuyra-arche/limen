//! Compact endpoint keys still resolve to one exact original relation.
use super::{Error, MemoId, NestId, ViewId};
use crate::{
    basis::mapping::{DeckId, ProtectCompletion, ProtectId, ProtectOutcome, ViewStorage},
    utils::{
        identity::treaty::{Generation, Key, Slot},
        sync::{
            local,
            treaty::{TurnMode, TurnWorkspace},
        },
    },
};
use std::boxed::Box;

#[test]
fn equal_directory_keys_cannot_exchange_use_targets_or_parents() {
    use crate::basis::{
        mapping::{LinkId, SpanId},
        pager::RecoveryRequestId,
    };
    let nest = NestId::unused();
    let key = Key::new((), Slot::new(0).unwrap(), Generation::FIRST);
    let span = SpanId::at(nest, key);
    let request = RecoveryRequestId::at(nest, key);
    let deck = DeckId::at(nest, key);
    let link = deck.link_target();
    let targets = [span.use_target(), request.use_target(), link];
    for target in targets {
        assert_eq!(
            SpanId::from_use(nest, target),
            (target == targets[0]).then_some(span)
        );
        assert_eq!(
            RecoveryRequestId::from_use(nest, target),
            (target == targets[1]).then_some(request)
        );
        assert_eq!(
            DeckId::for_target::<LinkId>(nest, target),
            (target == targets[2]).then_some(deck)
        );
        assert_eq!(DeckId::from_use(nest, target), None);
        assert_eq!(MemoId::from_use(nest, target), None);
        for foreign in [
            NestId::unused(),
            nest.with_generation(Generation::next(Some(nest.generation())).unwrap()),
        ] {
            assert_eq!(SpanId::from_use(foreign, target), None);
            assert_eq!(RecoveryRequestId::from_use(foreign, target), None);
            assert_eq!(DeckId::for_target::<LinkId>(foreign, target), None);
        }
    }
    assert_ne!(targets[0], targets[1]);
    assert_ne!(targets[1], targets[2]);
    assert_ne!(targets[0], targets[2]);
}

fn view() -> ViewId {
    let nest = NestId::unused();
    let successor = nest.with_generation(Generation::next(Some(nest.generation())).unwrap());
    let position = Key::new((), Slot::new(0).unwrap(), Generation::FIRST);
    let deck = DeckId::at(nest, position);
    let views = Box::leak(Box::new(ViewStorage::<1>::new()))
        .table(())
        .unwrap();
    let memo = MemoId::at(nest, position);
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
    use crate::basis::mapping::address::{published, storage};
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

                let id = state.next_region(nest, &state.memos).unwrap();
                let position = state.memos.position(interval).unwrap();
                state.memos.publish(
                    state.local_region(id).unwrap(),
                    position,
                    super::Memo::new(interval, metal::model::ByteOffset::new(17)),
                );
                let expected = inside.then_some(span);
                assert_eq!(state.memo(id).unwrap().placement(state, nest), expected);
                state.close_span(span).unwrap();
                assert_eq!(state.memo(id).unwrap().placement(state, nest), expected);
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
                    assert_eq!(state.memo(id).unwrap().placement(state, nest), None);
                    state.close_span(next).unwrap();
                    state.spans.remove(state.removable_span(next).unwrap());
                }
                state.settle_memo(id);
                assert!(matches!(state.memo(id), Err(Error::Gone)));
                if inside {
                    state.spans.remove(state.removable_span(span).unwrap());
                }
                let next = state.reserve_span(nest, interval, None).unwrap();
                assert_eq!(state.span_at(nest, interval.start()), Some(next));
                assert_eq!(state.check_map(span, interval), Err(Error::Gone));
                state.close_span(next).unwrap();
                state.spans.remove(state.removable_span(next).unwrap());
            }
        }
    });
}

#[test]
fn supplied_capacity_cannot_import_a_fabricated_exclusion() {
    use crate::basis::mapping::{Exclusion, PierId, QualificationId, address::storage};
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

#[test]
fn a_revoked_span_visits_only_its_own_retained_memos_without_starvation() {
    use crate::basis::mapping::address::{published, storage};
    use limen_treaty::model::{NestAddress, NestRange};

    // Visit in address order despite holes, unrelated neighbors, reverse
    // publication order and a first Memo that cannot settle yet.
    let range = |a, b| NestRange::new(NestAddress::new(a), NestAddress::new(b)).unwrap();
    published(storage::<2, 16>(), |state, nest| {
        let span = state.reserve_span(nest, range(4, 19), None).unwrap();
        assert_eq!(
            state.reserve_span(nest, range(19, u64::MAX), None),
            Err(Error::Scope)
        );
        let peer = state.reserve_span(nest, range(19, 65536), None).unwrap();
        let [last, high, low, first, mid] =
            [(19, 65536), (12, 19), (0, 4), (4, 7), (8, 10)].map(|(start, end)| {
                let interval = range(start, end);
                let placement = state.span_at(nest, interval.start());
                state.check_placement(nest, placement, interval).unwrap();
                let key = state.next_region(nest, &state.memos).unwrap();
                let position = state.memos.position(interval).unwrap();
                state.memos.publish(
                    key.local(),
                    position,
                    super::Memo::new(interval, metal::model::ByteOffset::new(0)),
                );
                key
            });
        assert_eq!(state.revoked_span_memo(nest, span), Err(Error::State));
        state.close_span(span).unwrap();
        state.close_span(peer).unwrap();
        for expected in [first, mid, high, first] {
            assert_eq!(state.revoked_span_memo(nest, span), Ok(Some(expected)));
            assert_eq!(state.revoked_span_memo(nest, peer), Ok(Some(last)));
        }
        state.settle_memo(mid);
        assert_eq!(state.revoked_span_memo(nest, span), Ok(Some(high)));
        state.settle_memo(high);
        assert_eq!(state.revoked_span_memo(nest, span), Ok(Some(first)));
        state.settle_memo(first);
        assert_eq!(state.revoked_span_memo(nest, span), Ok(None));
        state.spans.remove(state.removable_span(span).unwrap());
        let next = state.reserve_span(nest, range(4, 19), None).unwrap();
        state.close_span(next).unwrap();
        assert_eq!(state.revoked_span_memo(nest, span), Err(Error::Gone));
        assert_eq!(state.revoked_span_memo(nest, next), Ok(None));
        state.settle_memo(last);
        state.settle_memo(low);
        for id in [next, peer] {
            state.spans.remove(state.removable_span(id).unwrap());
        }
    });
}

#[test]
fn revocation_needs_no_memo_supply_for_an_unmapped_span() {
    use crate::basis::mapping::address::{published, storage};
    use limen_treaty::model::{NestAddress, NestRange};

    published(storage::<1, 0>(), |state, nest| {
        let domain = NestRange::new(NestAddress::new(0), NestAddress::new(65536)).unwrap();
        let span = state.reserve_span(nest, domain, None).unwrap();
        state.close_span(span).unwrap();
        assert_eq!(state.revoked_span_memo(nest, span), Ok(None));
        state.spans.remove(state.removable_span(span).unwrap());
    });
}

#[test]
fn pending_native_edit_retains_material_and_refuses_a_reused_position() {
    use crate::{basis::mapping::view::EffectPosition, custody::effect::EffectStorage};

    let first = view();
    let deck = first.deck();
    let (memo, position) = first.positions(deck);
    let peer = Key::new((), Slot::new(1).unwrap(), Generation::FIRST);
    let other = ViewId::at(deck, (peer, peer));
    let next = Key::new(
        (),
        position.slot(),
        Generation::next(Some(position.generation())).unwrap(),
    );
    let replacement = ViewId::at(deck, (memo, next));
    let mut supply = EffectStorage::<u64, 2>::new();
    let (a, b) = {
        let mut effects = supply.borrow();
        let a: EffectPosition = (first, effects.vacant().unwrap());
        // Native discovery can fail after choosing a position. Releasing
        // just the borrow must leave the identical vacancy available.
        {
            let _vacant = effects.vacancy().unwrap();
        }
        assert_eq!(effects.vacant(), Ok(a.1));
        assert_eq!(effects.retained(a), Err(Error::State));
        assert_eq!(effects.vacancy().unwrap().publish(first, 11), a.1);
        let b: EffectPosition = (other, effects.vacant().unwrap());
        assert_eq!(effects.vacancy().unwrap().publish(other, 22), b.1);
        assert_eq!(effects.vacant(), Err(Error::Capacity));
        effects.begin_edit(a).unwrap();
        *effects.editing_mut(a) = 33;
        // End this entire provider borrow while native work is pending.
        (a, b)
    };
    let mut effects = supply.borrow();
    assert_eq!(effects.editing(), Some(a));
    assert_eq!(effects.retained(a), Ok(&33));
    assert_eq!(effects.retained(b), Ok(&22));
    assert_eq!(effects.begin_edit(b), Err(Error::Busy));
    assert_eq!(effects.vacant(), Err(Error::Capacity));
    effects.require_removal(a);
    // The same native position in a different View generation cannot
    // observe the failure, take over the edit or consume its result.
    let reused = (replacement, a.1);
    assert_eq!(effects.begin_edit(reused), Err(Error::Busy));
    assert_eq!(effects.retained(reused), Err(Error::State));
    assert!(!effects.removing(replacement));
    assert_eq!(effects.editing(), Some(a));
    assert!(effects.removing(first));
    assert!(!effects.removing(other));
    effects.begin_edit(a).unwrap();
    assert!(effects.removing(first));
    assert_eq!(*effects.editing_mut(a), 33);
    effects.settle(a);
    assert_eq!(effects.editing(), None);
    assert_eq!(effects.vacant(), Ok(a.1));
    effects.begin_edit(b).unwrap();
    effects.complete_edit(b);
    assert_eq!(effects.editing(), None);
    assert_eq!(effects.retained(b), Ok(&22));
    assert_eq!(effects.vacant(), Ok(a.1));
    assert_eq!(effects.vacancy().unwrap().publish(replacement, 44), a.1);
    assert_eq!(effects.begin_edit(a), Err(Error::State));
    assert_eq!(effects.editing(), None);
    let current: EffectPosition = reused;
    assert!(!effects.removing(first));
    assert!(!effects.removing(replacement));
    assert_eq!(effects.retained(current), Ok(&44));
    effects.begin_edit(current).unwrap();
    effects.settle(current);
    effects.begin_edit(b).unwrap();
    effects.settle(b);
}

#[test]
fn an_unmapped_device_keeps_its_owner_until_logical_settlement() {
    use crate::custody::effect::EffectStorage;

    let view = view();
    let mut supply = EffectStorage::<Option<u64>, 1>::new();
    let ticket = {
        let mut effects = supply.borrow();
        let slot = effects.vacancy().unwrap().publish(view, Some(7));
        let ticket = (view, slot);
        effects.begin_edit(ticket).unwrap();
        // The actual unmap succeeded. Logical acknowledgement is busy.
        assert_eq!(effects.editing_mut(ticket).take(), Some(7));
        ticket
    };
    assert_eq!(supply.original(), Some(view));
    assert_eq!(supply.retained(view), Ok(&None));
    {
        let mut effects = supply.borrow();
        assert_eq!(effects.vacant(), Err(Error::Capacity));
        effects.begin_edit(ticket).unwrap();
        assert_eq!(effects.editing_mut(ticket).take(), None);
        effects.settle(ticket);
        assert_eq!(effects.vacant(), Ok(ticket.1));
    }
    assert_eq!(supply.original(), None);
    assert_eq!(supply.retained(view), Err(Error::State));
}

#[test]
fn a_draining_nest_keeps_the_span_until_the_original_memo_leaves() {
    use crate::basis::mapping::{
        SpanPhase,
        address::{published, storage},
    };
    use limen_treaty::model::{NestAddress, NestRange};

    published(storage::<1, 1>(), |state, nest| {
        let range = NestRange::new(NestAddress::new(4096), NestAddress::new(8192)).unwrap();
        let span = state.reserve_span(nest, range, None).unwrap();
        state.check_placement(nest, Some(span), range).unwrap();
        let memo = state.next_region(nest, &state.memos).unwrap();
        let position = state.memos.position(range).unwrap();
        state.memos.publish(
            memo.local(),
            position,
            super::Memo::new(range, metal::model::ByteOffset::new(0)),
        );
        assert_eq!(state.retirement_work(nest), Err(Error::Busy));
        state.nest_mut(nest).unwrap().close();
        state.begin_drain(nest).unwrap();
        assert_eq!(
            state.retirement_work(nest),
            Ok((Some(memo), Some((span, SpanPhase::Open))))
        );
        state.close_span(span).unwrap();
        assert_eq!(state.retirement_work(nest), Ok((Some(memo), None)));
        assert_eq!(state.removable_span(span), Err(Error::Busy));
        assert_eq!(state.memo_at(nest, range.start()), Some(memo));
        state.settle_memo(memo);
        assert_eq!(
            state.retirement_work(nest),
            Ok((None, Some((span, SpanPhase::Shutting))))
        );
        crate::basis::mapping::span::tests::settle(state, span).unwrap();
        assert_eq!(state.retirement_work(nest), Ok((None, None)));
        assert!(state.address_settled());
    });
}
