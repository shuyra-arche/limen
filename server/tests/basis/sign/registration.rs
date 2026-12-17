use super::{LocalTable, Registrations, SourceId};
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
    table
        .records
        .next_wide_issue(0, NonZeroU64::new(u64::MAX - 1).unwrap());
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
    assert_eq!(last.0.generation(), NonZeroU64::MAX);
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

#[test]
fn an_ungranted_link_still_pins_its_source_until_exact_retirement() {
    let mut left = Registrations::<1>::new();
    let mut right = Registrations::<1>::new();
    let mut waits = Tocks::<_, 1>::new();
    let wait = waits.arm(WaitSetId(1), 5).unwrap();
    let member = Member { wait, index: 0 };
    let source = SourceId {
        address: 1,
        generation: NonZeroU64::MIN,
    };
    let other = SourceId {
        address: 2,
        ..source
    };
    let first = left.reserve(source, member).unwrap();
    let peer = right.reserve(source, member).unwrap();
    assert!(left.has_waits());
    assert!(matches!(
        left.linked_grant(first, member),
        Err(WaitError::Gone)
    ));
    assert_eq!(left.reserve(other, member), Err(WaitError::Gone));
    assert_eq!(left.reserve(source, member), Err(WaitError::Capacity));
    left.publish(first, member, None);
    assert!(matches!(left.linked_grant(first, member), Ok(None)));
    assert!(matches!(
        left.linked_grant(peer, member),
        Err(WaitError::Gone)
    ));
    assert!(matches!(
        left.linked_grant(first, Member { index: 1, ..member }),
        Err(WaitError::Gone)
    ));
    right.rollback(peer, member);
    assert_eq!(left.reserve(other, member), Err(WaitError::Gone));
    left.retire(first, member);
    let new = left.reserve(other, member).unwrap();
    assert_ne!(new.target(), first.target());
    assert!(matches!(
        left.linked_grant(first, member),
        Err(WaitError::Gone)
    ));
    left.rollback(new, member);
    assert!(!left.has_waits() && !right.has_waits());
    waits.unarm(wait, 5).unwrap();
}
