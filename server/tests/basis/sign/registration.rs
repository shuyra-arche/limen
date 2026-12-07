use super::{Registrations, SourceId};
use crate::basis::sign::{Member, Tocks, WaitError, WaitSetId};
use core::num::NonZeroU64;

#[test]
fn rollback_consumes_source_generation_and_final_slot() {
    let mut table = Registrations::<1>::new();
    let mut tocks = Tocks::<_, 1>::new();
    let wait = tocks.arm(WaitSetId(1), 5).unwrap();
    let member = Member { wait, index: 0 };
    let source = SourceId {
        address: 1,
        generation: NonZeroU64::MIN,
    };
    table.records[0].generation = NonZeroU64::new(u64::MAX - 1).unwrap();
    let first = table.reserve(source, member).unwrap();
    let target = first.target();
    table.rollback(first, member);
    let next_source = SourceId {
        generation: NonZeroU64::new(2).unwrap(),
        ..source
    };
    let last = table.reserve(next_source, member).unwrap();
    assert_ne!(last, first);
    assert_ne!(last.target(), target);
    assert_eq!(last.generation, NonZeroU64::MAX);
    assert!(matches!(
        table.linked_grant(first, member),
        Err(WaitError::Gone)
    ));
    table.rollback(last, member);
    assert_eq!(
        table.reserve(next_source, member),
        Err(WaitError::IdentityExhausted)
    );
    assert!(!table.has_waits());
}
