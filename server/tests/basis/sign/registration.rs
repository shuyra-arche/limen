use super::{Member, Registrations, SourceId, WaitError};
use crate::basis::sign::{Tocks, WaitSetId};
use core::num::NonZeroU64;

#[test]
fn rollback_consumes_the_exact_source_registration() {
    let mut decisions = Tocks::<_, 1>::new();
    let wait = decisions.arm(WaitSetId(1), 1).unwrap();
    let member = Member { wait, index: 0 };
    let source = SourceId {
        address: 1,
        generation: NonZeroU64::MIN,
    };
    let mut registrations = Registrations::<1>::new();
    let original = registrations.reserve(source, member).unwrap();
    assert!(registrations.use_target(original, member).is_ok());
    let other = Member { wait, index: 1 };
    assert!(matches!(
        registrations.use_target(original, other),
        Err(WaitError::Gone)
    ));
    registrations.rollback(original, member);
    assert!(!registrations.has_waits());

    let replacement = registrations.reserve(source, member).unwrap();
    assert!(matches!(
        registrations.use_target(original, member),
        Err(WaitError::Gone)
    ));
    assert!(registrations.use_target(replacement, member).is_ok());
    assert_eq!(replacement.slot, original.slot);
    assert_ne!(replacement, original);
    assert!(matches!(
        registrations.original(original),
        Err(WaitError::Gone)
    ));
    registrations.publish(replacement, member, None);
    assert!(matches!(
        registrations.use_target(replacement, member),
        Err(WaitError::Gone)
    ));
    assert!(matches!(
        registrations.linked_grant(original, member),
        Err(WaitError::Gone)
    ));
    assert!(matches!(
        registrations.linked_grant(replacement, member),
        Ok(None)
    ));
    registrations.retire(replacement, member);
    assert!(!registrations.has_waits());

    let successor = SourceId {
        generation: NonZeroU64::new(2).unwrap(),
        ..source
    };
    let next = registrations.reserve(successor, member).unwrap();
    assert_ne!(next, replacement);
    assert_ne!(next, original);
    registrations.rollback(next, member);
    decisions.unarm(wait, 1).unwrap();
}

#[test]
fn rollback_of_final_registration_generation_permanently_retires_slot() {
    let mut decisions = Tocks::<_, 1>::new();
    let wait = decisions.arm(WaitSetId(1), 1).unwrap();
    let member = Member { wait, index: 0 };
    let source = SourceId {
        address: 1,
        generation: NonZeroU64::MIN,
    };
    let mut registrations = Registrations::<1>::new();
    registrations.records[0].generation = NonZeroU64::MAX;
    let original = registrations.reserve(source, member).unwrap();
    registrations.rollback(original, member);
    assert!(!registrations.has_waits());
    assert!(matches!(
        registrations.reserve(source, member),
        Err(WaitError::Capacity)
    ));
    assert!(matches!(
        registrations.linked_grant(original, member),
        Err(WaitError::Gone)
    ));
    decisions.unarm(wait, 1).unwrap();
}
