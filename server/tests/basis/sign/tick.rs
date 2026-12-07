use super::{Observations, TickError, WaitOutcome};
use crate::basis::sign::{Member, Tocks, WaitError, WaitSetId};

#[test]
fn a_raised_or_closed_tick_can_be_read_without_a_registration() {
    let mut tick = Observations::<0>::new();
    assert_eq!(tick.immediate(), Ok(None));
    assert_eq!(tick.lower(), Ok(false));
    tick.raise().unwrap();
    tick.raise().unwrap();
    assert_eq!(tick.immediate(), Ok(Some(WaitOutcome::Event)));
    assert_eq!(tick.lower(), Ok(true));
    assert_eq!(tick.immediate(), Ok(None));
    tick.shut();
    assert_eq!(tick.raise(), Err(TickError::Shutting));
    assert_eq!(tick.lower(), Err(TickError::Shutting));
    assert_eq!(tick.immediate(), Ok(Some(WaitOutcome::SourceShut)));
}

#[test]
fn a_source_rolls_back_private_links_and_retires_published_generations() {
    let mut tick = Observations::<1>::new();
    let mut peer = Observations::<1>::new();
    let wait = Tocks::<_, 1>::new().arm(WaitSetId(1), 5).unwrap();
    let member = Member { wait, index: 0 };
    let other = Member { wait, index: 1 };
    let source = tick.identity().source_id();
    let local = tick.links.reserve(source, member).unwrap();
    let peer_local = peer
        .links
        .reserve(peer.identity().source_id(), other)
        .unwrap();
    assert!(tick.links.linked_grant(peer_local, member).is_err());
    assert!(tick.links.linked_grant(local, other).is_err());
    assert!(
        tick.links
            .reserve(peer.identity().source_id(), other)
            .is_err()
    );
    assert_eq!(tick.links.reserve(source, other), Err(WaitError::Capacity));
    tick.links.rollback(local, member);
    let replacement = tick.links.reserve(source, member).unwrap();
    assert_ne!(replacement, local);
    assert!(tick.has_waits());
    assert!(tick.links.linked_grant(local, member).is_err());
    tick.links.publish(replacement, member, None);
    assert!(matches!(
        tick.links.linked_grant(replacement, member),
        Ok(None)
    ));
    assert!(tick.links.linked_grant(local, member).is_err());
    tick.links.retire(replacement, member);
    assert!(!tick.has_waits());
    let next = tick.links.reserve(source, other).unwrap();
    assert_ne!(next, local);
    assert_ne!(next, replacement);
    assert!(tick.links.linked_grant(local, other).is_err());
}
