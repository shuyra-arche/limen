use super::{
    CancelReason, DEADLINE_MEMBER, Decision, Member, ObservationDeadline, SignId, SourceDecision,
    SourceIndex, Tocks, WaitError, WaitOutcome, WaitSetId,
};
use crate::basis::sign::Deadlines;
use core::num::NonZeroU64;

#[test]
fn first_winner_survives_late_sources_and_waits_for_every_link() {
    let mut decisions = Tocks::<_, 2>::new();
    let owner = WaitSetId(1);
    let wait = decisions.arm(owner, 5).unwrap();
    decisions.bind_members(wait, 5, 2, false);
    let first = Member { wait, index: 0 };
    let second = Member { wait, index: 1 };
    decisions
        .select_member(second, 5, SourceDecision::Event)
        .unwrap();
    decisions
        .select_member(first, 5, SourceDecision::SourceShut)
        .unwrap();
    assert_eq!(
        decisions.cancel(wait, 5, CancelReason::Withdrawn),
        Ok(Decision::Event(SourceIndex(1)))
    );
    assert_eq!(
        decisions.cancel(wait, 6, CancelReason::Ending),
        Err(WaitError::Gone)
    );
    assert_eq!(decisions.unarm(wait, 5), Err(WaitError::State));
    decisions.release_member(first, 5);
    assert_eq!(decisions.retire(wait, 5), Err(WaitError::State));
    decisions.release_member(second, 5);
    let (winner, settled) = decisions.decision(wait, 5).unwrap().unwrap();
    assert!(settled);
    assert_eq!(winner.result().source, Some(1));
    decisions.retire(wait, 5).unwrap();
    let next = decisions.arm(owner, 5).unwrap();
    assert_ne!(next, wait);
    assert_eq!(
        decisions.cancel(wait, 5, CancelReason::Withdrawn),
        Err(WaitError::Gone)
    );
    assert_eq!(decisions.arm(WaitSetId(2), 5), Err(WaitError::Gone));
}

#[test]
fn unpublished_arm_consumes_its_generation() {
    let mut decisions = Tocks::<_, 1>::new();
    let owner = WaitSetId(1);
    let original = decisions.arm(owner, 1).unwrap();
    decisions.unarm(original, 1).unwrap();
    let replacement = decisions.arm(owner, 1).unwrap();
    assert_eq!(replacement.slot(), original.slot());
    assert_ne!(replacement, original);
    assert_eq!(decisions.check_wait(original, 1), Err(WaitError::Gone));
    assert_eq!(decisions.unarm(original, 1), Err(WaitError::Gone));
    assert_eq!(
        decisions.cancel(original, 1, CancelReason::Withdrawn),
        Err(WaitError::Gone)
    );
    assert_eq!(decisions.decision(replacement, 1), Ok(None));
    decisions.unarm(replacement, 1).unwrap();
}

#[test]
fn unpublished_arm_retires_the_final_generation() {
    let mut decisions = Tocks::<_, 1>::new();
    decisions.records[0].generation = NonZeroU64::MAX;
    let wait = decisions.arm(WaitSetId(1), 1).unwrap();
    decisions.unarm(wait, 1).unwrap();
    assert!(!decisions.has_waits());
    assert_eq!(decisions.check_wait(wait, 1), Err(WaitError::Gone));
    assert_eq!(decisions.arm(WaitSetId(1), 1), Err(WaitError::Capacity));
}

#[test]
fn cursor_visits_other_waiters_while_one_decision_awaits_delivery() {
    let mut decisions = Tocks::<_, 2>::new();
    let first = decisions.arm(WaitSetId(1), 5).unwrap();
    let second = decisions.arm(WaitSetId(1), 6).unwrap();
    decisions.cancel(first, 5, CancelReason::Withdrawn).unwrap();
    assert_eq!(decisions.active(None), Some((first, 5)));
    assert_eq!(decisions.active(None), Some((second, 6)));
    assert_eq!(decisions.active(None), Some((first, 5)));
}

#[test]
fn plain_service_cannot_skip_the_clock_dispatchers_next_wait() {
    let mut decisions = Tocks::<_, 2>::new();
    let mut deadlines = Deadlines::<_, 1>::new();
    let first = decisions.arm(WaitSetId(1), 5).unwrap();
    let second = decisions.arm(WaitSetId(1), 6).unwrap();
    let clock = SignId(1);
    decisions
        .bind_deadline(
            first,
            5,
            ObservationDeadline {
                sign: clock,
                registration: deadlines.arm(first, 40).unwrap(),
                count: 40,
            },
        )
        .unwrap();
    assert_eq!(decisions.active(None), None);
    assert_eq!(decisions.active(Some(SignId(2))), None);
    assert_eq!(decisions.active(Some(clock)), Some((first, 5)));
    assert_eq!(decisions.active(None), Some((second, 6)));
    assert_eq!(decisions.active(Some(clock)), Some((second, 6)));
    assert_eq!(decisions.active(None), None);
    assert_eq!(decisions.active(Some(clock)), Some((first, 5)));
}

#[test]
fn finite_wait_rechecks_clock_registration_and_time_before_timeout() {
    let mut decisions = Tocks::<u8, 1>::new();
    let mut deadlines = Deadlines::<_, 2>::new();
    let wait = decisions.arm(WaitSetId(1), 6).unwrap();
    let deadline = ObservationDeadline {
        sign: SignId(1),
        registration: deadlines.arm(wait, 40).unwrap(),
        count: 40,
    };
    let unrelated = deadlines.arm(wait, 41).unwrap();
    assert_eq!(decisions.deadline(wait, 6), Ok(None));
    assert_eq!(
        decisions.bind_deadline(wait, 7, deadline),
        Err(WaitError::Gone)
    );
    decisions.bind_deadline(wait, 6, deadline).unwrap();
    assert_eq!(
        decisions.bind_deadline(wait, 6, deadline),
        Err(WaitError::State)
    );
    assert_eq!(decisions.unarm(wait, 6), Err(WaitError::State));
    assert_eq!(
        decisions.clear_deadline(wait, 6, deadline),
        Err(WaitError::State)
    );
    for wrong in [
        ObservationDeadline {
            sign: SignId(2),
            ..deadline
        },
        ObservationDeadline {
            registration: unrelated,
            ..deadline
        },
        ObservationDeadline {
            count: 39,
            ..deadline
        },
    ] {
        assert_eq!(decisions.expire(wait, 6, wrong, 40), Err(WaitError::Gone));
    }
    assert_eq!(
        decisions.expire(wait, 6, deadline, 39),
        Err(WaitError::State)
    );
    assert_eq!(
        decisions.expire(wait, 7, deadline, 40),
        Err(WaitError::Gone)
    );
    assert_eq!(deadlines.discover_due(40, 1), 1);
    assert_eq!(
        decisions.expire(wait, 6, deadline, 40),
        Ok(Decision::TimedOut)
    );

    assert_eq!(
        decisions.cancel(wait, 6, CancelReason::Ending),
        Ok(Decision::TimedOut)
    );
    assert_eq!(
        decisions
            .decision(wait, 6)
            .unwrap()
            .unwrap()
            .0
            .result()
            .outcome,
        WaitOutcome::TimedOut
    );
    assert_eq!(decisions.retire(wait, 6), Err(WaitError::State));
    assert_eq!(
        decisions.clear_deadline(
            wait,
            6,
            ObservationDeadline {
                count: 41,
                ..deadline
            }
        ),
        Err(WaitError::Gone)
    );
    deadlines.withdraw(deadline.registration, wait).unwrap();
    decisions.clear_deadline(wait, 6, deadline).unwrap();
    assert_eq!(
        decisions.expire(wait, 6, deadline, 45),
        Err(WaitError::Gone)
    );
    assert_eq!(decisions.deadline(wait, 6), Ok(None));
    decisions.retire(wait, 6).unwrap();
    assert_eq!(
        decisions.clear_deadline(wait, 6, deadline),
        Err(WaitError::Gone)
    );
    assert_eq!(deadlines.earliest(), Some(41));
}

#[test]
fn source_or_cancellation_winner_keeps_original_deadline_until_cleanup() {
    for (candidate, expected) in [
        (SourceDecision::Event, Decision::Event(SourceIndex(0))),
        (
            SourceDecision::SourceShut,
            Decision::SourceShut(SourceIndex(0)),
        ),
        (
            SourceDecision::Revoked,
            Decision::Cancelled(CancelReason::Revoked(SourceIndex(0))),
        ),
    ] {
        let mut decisions = Tocks::<u8, 1>::new();
        let mut deadlines = Deadlines::<_, 1>::new();
        let wait = decisions.arm(WaitSetId(1), 8).unwrap();
        let deadline = ObservationDeadline {
            sign: SignId(5),
            registration: deadlines.arm(wait, 23).unwrap(),
            count: 23,
        };
        decisions.bind_deadline(wait, 8, deadline).unwrap();
        let member = Member { wait, index: 0 };
        decisions.bind_members(wait, 8, 1, false);
        decisions.select_member(member, 8, candidate).unwrap();
        assert_eq!(decisions.decision(wait, 8).unwrap().unwrap().0, expected);
        assert_eq!(expected.result().source, Some(0));
        decisions.release_member(member, 8);
        assert_eq!(decisions.expire(wait, 8, deadline, 23), Ok(expected));
        assert_eq!(decisions.deadline(wait, 8), Ok(Some(deadline)));
        assert_eq!(decisions.retire(wait, 8), Err(WaitError::State));
        deadlines.withdraw(deadline.registration, wait).unwrap();
        decisions.clear_deadline(wait, 8, deadline).unwrap();
        decisions.retire(wait, 8).unwrap();
        assert_eq!(deadlines.earliest(), None);
        assert!(!decisions.needs_service());
    }
}

#[test]
fn a_clock_services_pure_deadlines_alongside_one_wait_set_at_a_time() {
    let mut deadlines = Deadlines::<_, 4>::new();
    let mut decisions = Tocks::<u8, 2>::new();
    let mut peer = Tocks::<u8, 1>::new();
    let first = decisions.arm(WaitSetId(1), 1).unwrap();
    let second = decisions.arm(WaitSetId(1), 2).unwrap();
    let other = peer.arm(WaitSetId(2), 3).unwrap();

    let pure = deadlines.arm(4, 50).unwrap();
    assert_eq!(deadlines.observation(pure, 4), Ok(None));
    assert!(deadlines.accepts_owner(WaitSetId(1)));
    assert!(deadlines.accepts_owner(WaitSetId(2)));
    let early = deadlines.arm_observation(1, 10, first).unwrap();
    let late = deadlines.arm_observation(2, 30, second).unwrap();
    assert_eq!(deadlines.observation(early, 1), Ok(Some(first)));
    assert_eq!(deadlines.observation(late, 2), Ok(Some(second)));
    assert!(deadlines.has_capacity());
    assert!(!deadlines.accepts_owner(WaitSetId(2)));
    assert!(deadlines.arm_observation(3, 20, other).is_err());
    let pure_early = deadlines.arm(5, 5).unwrap();
    assert!(!deadlines.has_capacity());

    assert_eq!(deadlines.discover_due(10, 2), 2);
    assert_eq!(deadlines.due(), Some((pure_early, 5, 5)));
    deadlines.retire_due(pure_early, 5).unwrap();
    assert_eq!(deadlines.due(), Some((early, 1, 10)));
    deadlines.withdraw(early, 1).unwrap();
    assert!(deadlines.has_capacity());
    assert!(!deadlines.accepts_owner(WaitSetId(2)));
    deadlines.withdraw(late, 2).unwrap();
    deadlines.finish_observation(first);
    assert!(!deadlines.accepts_owner(WaitSetId(2)));
    deadlines.finish_observation(second);
    assert!(deadlines.accepts_owner(WaitSetId(2)));
    let replacement = deadlines.arm_observation(3, 20, other).unwrap();
    assert_eq!(deadlines.observation(replacement, 3), Ok(Some(other)));
    assert!(!deadlines.accepts_owner(WaitSetId(1)));
    assert!(deadlines.observation(early, 1).is_err());
    deadlines.withdraw(replacement, 3).unwrap();
    deadlines.finish_observation(other);
    assert_eq!(deadlines.earliest(), Some(50));
    assert_eq!(deadlines.observation(pure, 4), Ok(None));
}

#[test]
fn finite_observations_retain_one_service_clock_until_the_last_delivery() {
    let mut decisions = Tocks::<u8, 3>::new();
    let mut index = Deadlines::<_, 2>::new();
    let mut peer = Deadlines::<_, 1>::new();
    let first = decisions.arm(WaitSetId(1), 1).unwrap();
    let second = decisions.arm(WaitSetId(1), 2).unwrap();
    let third = decisions.arm(WaitSetId(1), 3).unwrap();
    let early = ObservationDeadline {
        sign: SignId(1),
        registration: index.arm_observation(1, 20, first).unwrap(),
        count: 20,
    };
    let late = ObservationDeadline {
        sign: SignId(1),
        registration: index.arm_observation(2, 30, second).unwrap(),
        count: 30,
    };
    let other = ObservationDeadline {
        sign: SignId(2),
        registration: peer.arm_observation(3, 15, third).unwrap(),
        count: 15,
    };

    assert_eq!(decisions.clock(), None);
    decisions.bind_deadline(first, 1, early).unwrap();
    decisions.bind_deadline(second, 2, late).unwrap();
    assert_eq!(
        decisions.bind_deadline(third, 3, other),
        Err(WaitError::Gone)
    );
    assert_eq!(decisions.deadline(third, 3), Ok(None));
    assert_eq!(
        decisions.cancel(first, 1, CancelReason::Withdrawn),
        Ok(Decision::Cancelled(CancelReason::Withdrawn))
    );
    assert_eq!(decisions.clock(), Some(early.sign));
    index.withdraw(early.registration, 1).unwrap();
    decisions.clear_deadline(first, 1, early).unwrap();
    assert_eq!(decisions.clock(), Some(late.sign));
    assert_eq!(
        decisions.bind_deadline(third, 3, other),
        Err(WaitError::Gone)
    );
    assert_eq!(
        decisions.cancel(second, 2, CancelReason::Ending),
        Ok(Decision::Cancelled(CancelReason::Ending))
    );
    index.withdraw(late.registration, 2).unwrap();
    decisions.clear_deadline(second, 2, late).unwrap();
    assert_eq!(decisions.deadline(first, 1), Ok(None));
    assert_eq!(decisions.deadline(second, 2), Ok(None));
    assert_eq!(decisions.service_clock(first, 1), Ok(Some(early.sign)));
    assert_eq!(decisions.service_clock(second, 2), Ok(Some(late.sign)));
    assert_eq!(decisions.service_clock(third, 3), Ok(None));
    decisions.retire(first, 1).unwrap();
    index.finish_observation(first);
    assert_eq!(
        decisions.bind_deadline(third, 3, other),
        Err(WaitError::Gone)
    );
    decisions.retire(second, 2).unwrap();
    index.finish_observation(second);
    assert_eq!(decisions.clock(), None);
    decisions.bind_deadline(third, 3, other).unwrap();
    assert_eq!(decisions.clock(), Some(other.sign));
    assert_eq!(decisions.service_clock(third, 3), Ok(Some(other.sign)));
}

#[test]
fn source_cancellation_retains_its_position_and_cannot_use_the_deadline_bit() {
    let mut decisions = Tocks::<_, 1>::new();
    let wait = decisions.arm(WaitSetId(1), 1).unwrap();
    decisions.bind_members(wait, 1, DEADLINE_MEMBER, false);
    let member = Member {
        wait,
        index: DEADLINE_MEMBER - 1,
    };
    let deadline = Member {
        wait,
        index: DEADLINE_MEMBER,
    };
    assert_eq!(
        decisions.select_member(deadline, 1, SourceDecision::Event),
        Err(WaitError::State)
    );
    assert_eq!(
        decisions.cancel(wait, 1, CancelReason::Revoked(SourceIndex(0))),
        Err(WaitError::State)
    );
    assert_eq!(decisions.decision(wait, 1), Ok(None));
    decisions
        .select_member(member, 1, SourceDecision::Revoked)
        .unwrap();
    let expected = Decision::Cancelled(CancelReason::Revoked(SourceIndex(31)));
    assert_eq!(
        decisions.cancel(wait, 1, CancelReason::Ending),
        Ok(expected)
    );
    assert_eq!(decisions.decision(wait, 1), Ok(Some((expected, false))));
    assert_eq!(expected.result().outcome, WaitOutcome::Cancelled);
    assert_eq!(expected.result().source, Some(31));
    assert_eq!(
        Decision::Cancelled(CancelReason::Ending).result().source,
        None
    );
    assert_eq!(
        Decision::Cancelled(CancelReason::Withdrawn).result().source,
        None
    );
}
