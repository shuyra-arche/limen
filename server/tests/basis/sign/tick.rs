use super::{Observations, TickArm, TickError, TickOutcome, TickWaitId};
use core::num::NonZeroU64;

fn arm<const N: usize>(source: &mut Observations<u8, N>, target: u8) -> TickWaitId {
    let TickArm::Armed(id) = source.arm(target).unwrap() else {
        panic!("expected a new registration");
    };
    id
}

#[test]
fn immediate_outcomes_ignore_capacity_and_only_lower_consumes() {
    let mut tick = Observations::<u8, 0>::new();
    assert_eq!(tick.arm(1), Err(TickError::Capacity));
    assert_eq!(tick.lower(), Ok(false));
    tick.raise().unwrap();
    tick.raise().unwrap();
    for target in [1, 2] {
        assert_eq!(tick.arm(target), Ok(TickArm::Immediate(TickOutcome::Event)));
    }
    assert_eq!(tick.lower(), Ok(true));
    assert_eq!(tick.lower(), Ok(false));
    tick.shut();
    tick.shut();
    assert_eq!(tick.raise(), Err(TickError::Shutting));
    assert_eq!(tick.lower(), Err(TickError::Shutting));
    assert_eq!(tick.arm(1), Ok(TickArm::Immediate(TickOutcome::SourceShut)));
    assert!(!tick.needs_service());
    assert_eq!(tick.probe(), None);
}

#[test]
fn only_a_still_raised_source_can_resolve_and_winners_survive_lower_and_shut() {
    let mut tick = Observations::<_, 2>::new();
    let first = arm(&mut tick, 1);
    let second = arm(&mut tick, 2);
    tick.raise().unwrap();
    assert_eq!(tick.lower(), Ok(true));
    assert_eq!(tick.probe(), None);
    assert_eq!(tick.tocks.retire(first, 1), Err(TickError::State));

    tick.raise().unwrap();
    assert_eq!(tick.probe(), Some((first, 1, TickOutcome::Event)));
    assert_eq!(tick.tocks.unarm(first, 1), Err(TickError::State));
    assert_eq!(tick.lower(), Ok(true));
    assert!(tick.needs_service());
    assert_eq!(tick.probe(), None);
    assert_eq!(tick.arm(3), Err(TickError::Capacity));

    tick.shut();
    assert_eq!(tick.probe(), Some((first, 1, TickOutcome::Event)));
    assert_eq!(tick.probe(), Some((second, 2, TickOutcome::SourceShut)));
    assert_eq!(tick.tocks.cancel(first, 1), Ok(TickOutcome::Event));
    assert_eq!(tick.tocks.cancel(second, 2), Ok(TickOutcome::SourceShut));
    tick.tocks.retire(second, 2).unwrap();
    assert_eq!(tick.tocks.retire(second, 2), Err(TickError::Gone));
    assert!(tick.needs_service());
    tick.tocks.retire(first, 1).unwrap();
    assert!(!tick.needs_service());
}

#[test]
fn wrong_source_target_or_generation_cannot_cancel_or_retire() {
    let mut first = Observations::<_, 1>::new();
    let mut second = Observations::<_, 1>::new();
    let stale = arm(&mut first, 4);
    let other = arm(&mut second, 4);
    assert_ne!(stale, other);
    assert_eq!(first.tocks.cancel(other, 4), Err(TickError::Gone));
    assert_eq!(first.tocks.cancel(stale, 5), Err(TickError::Gone));
    assert_eq!(first.tocks.cancel(stale, 4), Ok(TickOutcome::Cancelled));
    first.raise().unwrap();
    assert_eq!(first.probe(), Some((stale, 4, TickOutcome::Cancelled)));
    assert_eq!(first.tocks.retire(other, 4), Err(TickError::Gone));
    assert_eq!(first.tocks.retire(stale, 5), Err(TickError::Gone));
    first.tocks.retire(stale, 4).unwrap();
    first.lower().unwrap();
    let next = arm(&mut first, 4);
    assert_ne!(stale, next);
    assert_eq!(first.tocks.cancel(stale, 4), Err(TickError::Gone));
    assert_eq!(first.tocks.retire(stale, 4), Err(TickError::Gone));
    assert!(!first.needs_service());
}

#[test]
fn rejected_arm_preserves_the_last_generation_and_published_settlement_retires_it() {
    let mut tick = Observations::<_, 1>::new();
    tick.tocks.records[0].generation = NonZeroU64::MAX;
    let unpublished = arm(&mut tick, 1);
    tick.tocks.unarm(unpublished, 1).unwrap();
    let accepted = arm(&mut tick, 1);
    assert_eq!(accepted.generation, NonZeroU64::MAX);
    assert_eq!(tick.tocks.cancel(accepted, 1), Ok(TickOutcome::Cancelled));
    tick.tocks.retire(accepted, 1).unwrap();
    assert_eq!(tick.arm(2), Err(TickError::Capacity));
}

#[test]
fn service_keeps_visiting_other_waiters_while_one_target_cannot_settle() {
    let mut tick = Observations::<_, 3>::new();
    let pending = arm(&mut tick, 5);
    let second = arm(&mut tick, 6);
    let third = arm(&mut tick, 7);
    tick.raise().unwrap();
    assert_eq!(tick.probe(), Some((pending, 5, TickOutcome::Event)));
    assert_eq!(tick.probe(), Some((second, 6, TickOutcome::Event)));
    tick.tocks.retire(second, 6).unwrap();
    assert_eq!(tick.probe(), Some((third, 7, TickOutcome::Event)));
    tick.tocks.retire(third, 7).unwrap();
    assert_eq!(tick.lower(), Ok(true));
    assert_eq!(tick.probe(), Some((pending, 5, TickOutcome::Event)));
    assert_eq!(tick.probe(), None);
    assert_eq!(tick.probe(), None);
    assert_eq!(tick.probe(), Some((pending, 5, TickOutcome::Event)));
    tick.tocks.retire(pending, 5).unwrap();
    assert!(!tick.needs_service());
}

#[test]
fn finite_wait_rechecks_clock_registration_and_time_before_timeout() {
    use super::{super::deadlines::Deadlines, SignId, TickDeadline};
    let mut tick = Observations::<_, 1>::new();
    let mut deadlines = Deadlines::<_, 2>::new();
    let wait = arm(&mut tick, 6);
    let deadline = TickDeadline {
        sign: SignId(1),
        registration: deadlines.arm(wait, 40).unwrap(),
        count: 40,
    };
    let unrelated = deadlines.arm(wait, 41).unwrap();
    assert_eq!(tick.tocks.deadline(wait, 6), Ok(None));
    assert_eq!(
        tick.tocks.bind_deadline(wait, 7, deadline),
        Err(TickError::Gone)
    );
    tick.tocks.bind_deadline(wait, 6, deadline).unwrap();
    assert_eq!(
        tick.tocks.bind_deadline(wait, 6, deadline),
        Err(TickError::State)
    );
    assert_eq!(tick.tocks.unarm(wait, 6), Err(TickError::State));
    assert_eq!(
        tick.tocks.clear_deadline(wait, 6, deadline),
        Err(TickError::State)
    );
    for wrong in [
        TickDeadline {
            sign: SignId(2),
            ..deadline
        },
        TickDeadline {
            registration: unrelated,
            ..deadline
        },
        TickDeadline {
            count: 39,
            ..deadline
        },
    ] {
        assert_eq!(tick.tocks.expire(wait, 6, wrong, 40), Err(TickError::Gone));
    }
    assert_eq!(
        tick.tocks.expire(wait, 6, deadline, 39),
        Err(TickError::State)
    );
    assert_eq!(
        tick.tocks.expire(wait, 7, deadline, 40),
        Err(TickError::Gone)
    );
    assert_eq!(deadlines.discover_due(40, 1), 1);
    assert_eq!(
        tick.tocks.expire(wait, 6, deadline, 40),
        Ok(TickOutcome::TimedOut)
    );
    tick.raise().unwrap();
    tick.shut();
    assert_eq!(tick.tocks.cancel(wait, 6), Ok(TickOutcome::TimedOut));
    assert_eq!(tick.probe(), Some((wait, 6, TickOutcome::TimedOut)));
    assert_eq!(tick.tocks.retire(wait, 6), Err(TickError::State));
    assert_eq!(
        tick.tocks.clear_deadline(
            wait,
            6,
            TickDeadline {
                count: 41,
                ..deadline
            }
        ),
        Err(TickError::Gone)
    );
    deadlines.withdraw(deadline.registration, wait).unwrap();
    tick.tocks.clear_deadline(wait, 6, deadline).unwrap();
    assert_eq!(
        tick.tocks.expire(wait, 6, deadline, 45),
        Err(TickError::Gone)
    );
    assert_eq!(tick.tocks.deadline(wait, 6), Ok(None));
    tick.tocks.retire(wait, 6).unwrap();
    assert_eq!(
        tick.tocks.clear_deadline(wait, 6, deadline),
        Err(TickError::Gone)
    );
    assert_eq!(deadlines.earliest(), Some(41));
}

#[test]
fn source_or_cancellation_winner_keeps_original_deadline_until_cleanup() {
    use super::{super::deadlines::Deadlines, SignId, TickDeadline};
    for outcome in [
        TickOutcome::Event,
        TickOutcome::SourceShut,
        TickOutcome::Cancelled,
    ] {
        let mut tick = Observations::<_, 1>::new();
        let mut deadlines = Deadlines::<_, 1>::new();
        let wait = arm(&mut tick, 8);
        let deadline = TickDeadline {
            sign: SignId(5),
            registration: deadlines.arm(wait, 23).unwrap(),
            count: 23,
        };
        tick.tocks.bind_deadline(wait, 8, deadline).unwrap();
        match outcome {
            TickOutcome::Event => tick.raise().unwrap(),
            TickOutcome::SourceShut => tick.shut(),
            TickOutcome::Cancelled => {
                tick.tocks.cancel(wait, 8).unwrap();
            }
            TickOutcome::TimedOut => unreachable!(),
        }
        assert_eq!(tick.probe(), Some((wait, 8, outcome)));
        assert_eq!(tick.tocks.expire(wait, 8, deadline, 23), Ok(outcome));
        assert_eq!(tick.tocks.deadline(wait, 8), Ok(Some(deadline)));
        assert_eq!(tick.tocks.retire(wait, 8), Err(TickError::State));
        deadlines.withdraw(deadline.registration, wait).unwrap();
        tick.tocks.clear_deadline(wait, 8, deadline).unwrap();
        tick.tocks.retire(wait, 8).unwrap();
        assert_eq!(deadlines.earliest(), None);
        assert!(!tick.needs_service());
    }
}

#[test]
fn a_clock_services_pure_deadlines_alongside_one_resident_tick_at_a_time() {
    use super::super::deadlines::Deadlines;

    let mut deadlines = Deadlines::<_, 4>::new();
    let mut tick = Observations::<_, 2>::new();
    let mut peer = Observations::<_, 1>::new();
    let first = arm(&mut tick, 1);
    let second = arm(&mut tick, 2);
    let other = arm(&mut peer, 3);

    let pure = deadlines.arm(4, 50).unwrap();
    assert_eq!(deadlines.observation(pure, 4), Ok(None));
    assert!(deadlines.accepts_owner(super::ObservationOwner::Tick(tick.identity())));
    assert!(deadlines.accepts_owner(super::ObservationOwner::Tick(peer.identity())));
    let early = deadlines.arm_observation(1, 10, first).unwrap();
    let late = deadlines.arm_observation(2, 30, second).unwrap();
    assert_eq!(deadlines.observation(early, 1), Ok(Some(first)));
    assert_eq!(deadlines.observation(late, 2), Ok(Some(second)));
    assert!(deadlines.has_capacity());
    assert!(!deadlines.accepts_owner(super::ObservationOwner::Tick(peer.identity())));
    assert!(deadlines.arm_observation(3, 20, other).is_err());
    let pure_early = deadlines.arm(5, 5).unwrap();
    assert!(!deadlines.has_capacity());

    assert_eq!(deadlines.discover_due(10, 2), 2);
    assert_eq!(deadlines.due(), Some((pure_early, 5, 5)));
    deadlines.retire_due(pure_early, 5).unwrap();
    assert_eq!(deadlines.due(), Some((early, 1, 10)));
    deadlines.withdraw(early, 1).unwrap();
    assert!(deadlines.has_capacity());
    assert!(!deadlines.accepts_owner(super::ObservationOwner::Tick(peer.identity())));
    deadlines.withdraw(late, 2).unwrap();
    deadlines.finish_observation(first);
    assert!(!deadlines.accepts_owner(super::ObservationOwner::Tick(peer.identity())));
    deadlines.finish_observation(second);
    assert!(deadlines.accepts_owner(super::ObservationOwner::Tick(peer.identity())));
    let replacement = deadlines.arm_observation(3, 20, other).unwrap();
    assert_eq!(deadlines.observation(replacement, 3), Ok(Some(other)));
    assert!(!deadlines.accepts_owner(super::ObservationOwner::Tick(tick.identity())));
    assert!(deadlines.observation(early, 1).is_err());
    deadlines.withdraw(replacement, 3).unwrap();
    deadlines.finish_observation(other);
    assert_eq!(deadlines.earliest(), Some(50));
    assert_eq!(deadlines.observation(pure, 4), Ok(None));
}

#[test]
fn finite_observations_retain_one_service_clock_until_the_last_delivery() {
    use super::{super::deadlines::Deadlines, SignId, TickDeadline};

    let mut tick = Observations::<_, 3>::new();
    let mut index = Deadlines::<_, 2>::new();
    let mut peer = Deadlines::<_, 1>::new();
    let first = arm(&mut tick, 1);
    let second = arm(&mut tick, 2);
    let third = arm(&mut tick, 3);
    let early = TickDeadline {
        sign: SignId(1),
        registration: index.arm_observation(1, 20, first).unwrap(),
        count: 20,
    };
    let late = TickDeadline {
        sign: SignId(1),
        registration: index.arm_observation(2, 30, second).unwrap(),
        count: 30,
    };
    let other = TickDeadline {
        sign: SignId(2),
        registration: peer.arm_observation(3, 15, third).unwrap(),
        count: 15,
    };

    assert_eq!(tick.tocks.clock(), None);
    tick.tocks.bind_deadline(first, 1, early).unwrap();
    tick.tocks.bind_deadline(second, 2, late).unwrap();
    assert_eq!(
        tick.tocks.bind_deadline(third, 3, other),
        Err(TickError::Gone)
    );
    assert_eq!(tick.tocks.deadline(third, 3), Ok(None));
    assert_eq!(tick.tocks.cancel(first, 1), Ok(TickOutcome::Cancelled));
    assert_eq!(tick.tocks.clock(), Some(early.sign));
    index.withdraw(early.registration, 1).unwrap();
    tick.tocks.clear_deadline(first, 1, early).unwrap();
    assert_eq!(tick.tocks.clock(), Some(late.sign));
    assert_eq!(
        tick.tocks.bind_deadline(third, 3, other),
        Err(TickError::Gone)
    );
    assert_eq!(tick.tocks.cancel(second, 2), Ok(TickOutcome::Cancelled));
    index.withdraw(late.registration, 2).unwrap();
    tick.tocks.clear_deadline(second, 2, late).unwrap();
    assert_eq!(tick.tocks.deadline(first, 1), Ok(None));
    assert_eq!(tick.tocks.deadline(second, 2), Ok(None));
    assert_eq!(tick.tocks.service_clock(first, 1), Ok(Some(early.sign)));
    assert_eq!(tick.tocks.service_clock(second, 2), Ok(Some(late.sign)));
    assert_eq!(tick.tocks.service_clock(third, 3), Ok(None));
    tick.tocks.retire(first, 1).unwrap();
    index.finish_observation(first);
    assert_eq!(
        tick.tocks.bind_deadline(third, 3, other),
        Err(TickError::Gone)
    );
    tick.tocks.retire(second, 2).unwrap();
    index.finish_observation(second);
    assert_eq!(tick.tocks.clock(), None);
    tick.tocks.bind_deadline(third, 3, other).unwrap();
    assert_eq!(tick.tocks.clock(), Some(other.sign));
    assert_eq!(tick.tocks.service_clock(third, 3), Ok(Some(other.sign)));
}
