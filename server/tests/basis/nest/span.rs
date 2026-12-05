//! A local reservation has one admission gate and retains its identity
//! and range through settlement.
use super::{Error, NestId, NestRange, SpanIndex, SpanPhase, SpanStorage};
use crate::metal::identity::treaty::Generation;
use limen_treaty::model::NestAddress;
use std::boxed::Box;

#[test]
fn span_shutdown_does_not_release_the_reserved_range() {
    let storage = Box::leak(Box::new(SpanStorage::<1>::new()));
    let mut spans = SpanIndex::new(storage).unwrap();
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
    assert_eq!(spans.close(id), Err(Error::Gone));
    assert_eq!(spans.check_map(next, range), Ok(()));
    spans.close(next).unwrap();
    spans.settle(next).unwrap();
    assert!(spans.is_empty());
}
