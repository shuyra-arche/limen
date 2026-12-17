//! A local reservation has one admission gate and retains its identity
//! and range through settlement.
use super::{Error, NestId, NestRange, Regions, SpanPhase, SpanStorage};
use crate::utils::identity::treaty::Generation;
use limen_treaty::model::NestAddress;
use std::boxed::Box;

#[test]
fn span_shutdown_does_not_release_the_reserved_range() {
    let storage = Box::leak(Box::new(SpanStorage::<1>::new()));
    let mut spans = Regions::new(&mut storage.0).unwrap();
    let nest = NestId {
        scope: 1,
        generation: Generation::FIRST,
    };
    let range = NestRange::new(NestAddress::new(4096), NestAddress::new(8192)).unwrap();
    let id = spans.reserve(nest, range).unwrap();

    assert_eq!(spans.observe(id).unwrap().phase, SpanPhase::Open);
    assert_eq!(spans.check_map(id, range), Ok(()));
    assert_eq!(spans.settle(id), Err(Error::State));

    spans.close(id).unwrap();
    spans.close(id).unwrap();
    assert_eq!(spans.observe(id).unwrap().phase, SpanPhase::Shutting);
    assert_eq!(spans.check_map(id, range), Err(Error::Shut));
    assert_eq!(spans.reserve(nest, range), Err(Error::Conflict));

    spans.settle(id).unwrap();
    assert_eq!(spans.observe(id), Err(Error::Gone));

    let next = spans.reserve(nest, range).unwrap();
    assert_ne!(next, id);
    let read = &spans;
    let foreign = super::SpanId(crate::utils::identity::treaty::Key::new(
        NestId { scope: 2, ..nest },
        next.0.slot(),
        next.0.generation(),
    ));
    for stale in [id, foreign] {
        assert_eq!(read.observe(stale), Err(Error::Gone));
        assert!(matches!(read.authorization(stale), Err(Error::Gone)));
        assert_eq!(read.check_map(stale, range), Err(Error::Gone));
    }
    assert_eq!(read.observe(next).unwrap().phase, SpanPhase::Open);
    assert_eq!(spans.close(id), Err(Error::Gone));
    assert_eq!(spans.check_map(next, range), Ok(()));
    spans.close(next).unwrap();
    spans.settle(next).unwrap();
    assert!(spans.is_empty());
}

#[test]
fn span_lookup_and_source_withdrawal_preserve_reservation_identity() {
    use super::Source;
    let storage = Box::leak(Box::new(SpanStorage::<3>::new()));
    let mut spans = Regions::new(&mut storage.0).unwrap();
    let nest = NestId {
        scope: 1,
        generation: Generation::FIRST,
    };
    let addr = NestAddress::new;
    let first = NestRange::new(addr(4096), addr(8192)).unwrap();
    let second = NestRange::new(addr(8192), addr(12288)).unwrap();
    let last = NestRange::new(addr(16384), addr(20480)).unwrap();
    let b = spans.reserve(nest, second).unwrap();
    let a = spans.reserve(nest, first).unwrap();
    let c = spans.reserve(nest, last).unwrap();

    assert_eq!(spans.containing(addr(4095)), None);
    assert_eq!(spans.containing(addr(4096)), Some(a));
    assert_eq!(spans.containing(addr(8191)), Some(a));
    assert_eq!(spans.containing(addr(8192)), Some(b));
    assert_eq!(spans.containing(addr(12288)), None);
    assert_eq!(spans.containing(addr(16384)), Some(c));

    let source = crate::utils::identity::treaty::Slot::new(7).unwrap();
    spans.bind_source(b, source);
    assert!(matches!(spans.source(b), Ok(Source::Bound(slot)) if slot == source));
    spans.close(b).unwrap();
    assert_eq!(spans.settle(b), Err(Error::Busy));
    spans.withdraw_source(b, source);
    assert!(matches!(spans.source(b), Ok(Source::Withdrawn)));
    assert_eq!(spans.is_recoverable(b), Ok(true));
    assert_eq!(spans.containing(addr(8192)), Some(b));
    spans.settle(b).unwrap();

    let replacement = spans.reserve(nest, second).unwrap();
    assert_ne!(replacement, b);
    assert_eq!(spans.containing(addr(8192)), Some(replacement));
    assert!(matches!(spans.source(replacement), Ok(Source::Plain)));
    assert!(matches!(spans.source(b), Err(Error::Gone)));
}

#[test]
fn guard_occupies_the_span_but_never_authorizes_a_leaf() {
    let mut spans = Regions::new(&mut Box::leak(Box::new(SpanStorage::<2>::new())).0).unwrap();
    let nest = NestId {
        scope: 1,
        generation: Generation::FIRST,
    };
    let range = |a, b| NestRange::new(NestAddress::new(a), NestAddress::new(b)).unwrap();
    let whole = range(4096, 24576);
    let id = spans
        .reserve_suffix(nest, whole, NestAddress::new(8192))
        .unwrap();
    assert_eq!(spans.check_map(id, whole), Err(Error::Scope));
    assert_eq!(spans.check_map(id, range(4096, 8192)), Err(Error::Scope));
    assert_eq!(spans.check_map(id, range(8192, 24576)), Ok(()));
    assert_eq!(spans.reserve(nest, range(4096, 8192)), Err(Error::Conflict));
    spans.close(id).unwrap();
    assert_eq!(spans.conflict(whole), Some(whole));
    spans.settle(id).unwrap();
    assert_eq!(spans.conflict(whole), None);
}

#[test]
fn blocked_retirement_keeps_its_range_and_advances_past_reused_slots() {
    let mut spans = Regions::new(&mut Box::leak(Box::new(SpanStorage::<3>::new())).0).unwrap();
    let nest = NestId {
        scope: 1,
        generation: Generation::FIRST,
    };
    let range =
        |start, end| NestRange::new(NestAddress::new(start), NestAddress::new(end)).unwrap();
    let left = range(4096, 8192);
    let middle = range(8192, 12288);
    let right = range(12288, 16384);
    // Issue out of address order so a slot cursor would choose a different record.
    let b = spans.reserve(nest, middle).unwrap();
    let a = spans.reserve(nest, left).unwrap();
    let c = spans.reserve(nest, right).unwrap();
    let source = crate::utils::identity::treaty::Slot::new(0).unwrap();
    spans.bind_source(a, source);
    spans.close(a).unwrap();
    assert_eq!(
        spans.next_retirement(),
        Some((a, SpanPhase::Shutting, left))
    );
    assert_eq!(spans.settle(a), Err(Error::Busy));
    assert_eq!(spans.reserve(nest, left), Err(Error::Conflict));
    assert_eq!(spans.next_retirement(), Some((b, SpanPhase::Open, middle)));
    spans.close(b).unwrap();
    spans.settle(b).unwrap();
    let replacement = spans.reserve(nest, middle).unwrap();
    assert_ne!(b, replacement);
    assert_eq!(spans.close(b), Err(Error::Gone));
    assert_eq!(spans.next_retirement(), Some((c, SpanPhase::Open, right)));
    assert_eq!(
        spans.next_retirement(),
        Some((a, SpanPhase::Shutting, left))
    );
    spans.withdraw_source(a, source);
    spans.settle(a).unwrap();
    assert_eq!(
        spans.next_retirement(),
        Some((replacement, SpanPhase::Open, middle))
    );
    for id in [replacement, c] {
        spans.close(id).unwrap();
        spans.settle(id).unwrap();
    }
    assert_eq!(spans.next_retirement(), None);
}

#[test]
fn a_layer_can_change_owner_only_after_the_last_original_range_leaves() {
    let storage = Box::leak(Box::new(SpanStorage::<2>::new()));
    let mut spans = Regions::new(&mut storage.0).unwrap();
    let first = NestId {
        scope: 1,
        generation: Generation::FIRST,
    };
    let next = NestId {
        generation: Generation::next(Some(first.generation)).unwrap(),
        ..first
    };
    let addr = NestAddress::new;
    let left = NestRange::new(addr(0), addr(4096)).unwrap();
    let right = NestRange::new(addr(4096), addr(8192)).unwrap();
    let original = spans.reserve(first, left).unwrap();
    spans.close(original).unwrap();
    assert_eq!(spans.reserve(next, right), Err(Error::Scope));
    assert_eq!(spans.containing(left.start()), Some(original));
    spans.settle(original).unwrap();
    let replacement = spans.reserve(next, left).unwrap();
    assert_eq!(original.0.slot(), replacement.0.slot());
    assert_ne!(original.0.generation(), replacement.0.generation());
    assert_eq!(replacement.0.scope(), next);
    let foreign = super::SpanId(crate::utils::identity::treaty::Key::new(
        first,
        replacement.0.slot(),
        replacement.0.generation(),
    ));
    assert_eq!(spans.close(original), Err(Error::Gone));
    assert_eq!(spans.close(foreign), Err(Error::Gone));
    assert_eq!(
        spans.next_retirement(),
        Some((replacement, SpanPhase::Open, left))
    );
    spans.close(replacement).unwrap();
    spans.settle(replacement).unwrap();
    assert!(spans.is_empty());
}
