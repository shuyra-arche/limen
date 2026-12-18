use super::{Member, ObservationDeadline, SignId, Tocks, WaitError, WaitOutcome, WaitSetId};
use crate::basis::sign::{DeadlineFailure, Deadlines};
use core::num::NonZeroU64;

#[test]
fn first_winner_survives_late_sources_and_waits_for_every_link() {
    let mut decisions = Tocks::<_, 2>::new();
    let owner = WaitSetId(1);
    let wait = decisions.arm(owner, 5).unwrap();
    decisions.bind_members(wait, 5, 2);
    let first = Member { wait, index: 0 };
    let second = Member { wait, index: 1 };
    decisions
        .select_member(second, 5, WaitOutcome::Event)
        .unwrap();
    decisions
        .select_member(first, 5, WaitOutcome::SourceShut)
        .unwrap();
    assert_eq!(decisions.cancel(wait, 5), Ok(WaitOutcome::Event));
    assert_eq!(decisions.cancel(wait, 6), Err(WaitError::Gone));
    assert_eq!(decisions.unarm(wait, 5), Err(WaitError::State));
    decisions.release_member(first, 5);
    assert_eq!(decisions.retire(wait, 5), Err(WaitError::State));
    decisions.release_member(second, 5);
    let (winner, settled) = decisions.decision(wait, 5).unwrap().unwrap();
    assert!(settled);
    assert_eq!(winner.source, Some(1));
    decisions.retire(wait, 5).unwrap();
    let next = decisions.arm(owner, 5).unwrap();
    assert_ne!(next, wait);
    assert_eq!(decisions.cancel(wait, 5), Err(WaitError::Gone));
    assert_eq!(decisions.arm(WaitSetId(2), 5), Err(WaitError::Gone));
}

#[test]
fn private_rollback_consumes_even_the_final_generation() {
    let mut decisions = Tocks::<_, 1>::new();
    decisions
        .records
        .next_wide_issue(0, NonZeroU64::new(u64::MAX - 1).unwrap());
    let first = decisions.arm(WaitSetId(1), 1).unwrap();
    decisions.unarm(first, 1).unwrap();
    let last = decisions.arm(WaitSetId(1), 1).unwrap();
    assert_ne!(last, first);
    assert_eq!(last.0.generation(), NonZeroU64::MAX);
    assert_eq!(decisions.cancel(first, 1), Err(WaitError::Gone));
    decisions.unarm(last, 1).unwrap();
    assert_eq!(
        decisions.arm(WaitSetId(1), 1),
        Err(WaitError::IdentityExhausted)
    );
}

#[test]
fn source_selection_cannot_forge_a_deadline_or_a_source_index() {
    let mut decisions = Tocks::<_, 1>::new();
    let wait = decisions.arm(WaitSetId(1), 5).unwrap();
    decisions.bind_members(wait, 5, 1);
    let source = Member { wait, index: 0 };
    let deadline = Member { wait, index: 32 };
    assert_eq!(decisions.includes(deadline, 5), Ok(false));
    assert_eq!(
        decisions.select_member(source, 5, WaitOutcome::TimedOut),
        Err(WaitError::State)
    );
    assert_eq!(
        decisions.select_member(deadline, 5, WaitOutcome::Event),
        Err(WaitError::State)
    );
    assert_eq!(
        decisions.includes(Member { wait, index: 255 }, 5),
        Err(WaitError::Gone)
    );
    assert_eq!(decisions.decision(wait, 5), Ok(None));
    decisions
        .select_member(source, 5, WaitOutcome::Cancelled)
        .unwrap();
    assert_eq!(
        decisions.decision(wait, 5).unwrap().unwrap().0.source,
        Some(0)
    );
}

#[test]
fn cursor_visits_other_waiters_while_one_decision_awaits_delivery() {
    let mut decisions = Tocks::<_, 2>::new();
    let first = decisions.arm(WaitSetId(1), 5).unwrap();
    let second = decisions.arm(WaitSetId(1), 6).unwrap();
    decisions.cancel(first, 5).unwrap();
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
    let deadline_member = Member { wait, index: 32 };
    assert_eq!(decisions.includes(deadline_member, 6), Ok(true));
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
        Ok(WaitOutcome::TimedOut)
    );

    assert_eq!(decisions.cancel(wait, 6), Ok(WaitOutcome::TimedOut));
    assert_eq!(
        decisions.decision(wait, 6).unwrap().unwrap().0.outcome,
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
    assert_eq!(decisions.includes(deadline_member, 6), Ok(false));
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
    for outcome in [
        WaitOutcome::Event,
        WaitOutcome::SourceShut,
        WaitOutcome::Cancelled,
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
        decisions.bind_members(wait, 8, 1);
        decisions.select_member(member, 8, outcome).unwrap();
        assert_eq!(
            decisions.decision(wait, 8).unwrap().unwrap().0.outcome,
            outcome
        );
        decisions.release_member(member, 8);
        // Even a losing source must still name an outstanding member, and a
        // late timeout needs both the original clock and a valid lower bound.
        assert_eq!(
            decisions.select_member(member, 8, WaitOutcome::Event),
            Err(WaitError::Gone)
        );
        assert_eq!(
            decisions.expire(wait, 8, deadline, 22),
            Err(WaitError::State)
        );
        assert_eq!(
            decisions.expire(
                wait,
                8,
                ObservationDeadline {
                    sign: SignId(6),
                    ..deadline
                },
                23
            ),
            Err(WaitError::Gone)
        );
        assert_eq!(decisions.expire(wait, 8, deadline, 23), Ok(outcome));
        assert_eq!(
            decisions.decision(wait, 8).unwrap().unwrap().0.source,
            Some(0)
        );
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
fn all_sources_and_the_deadline_settle_independently_of_the_winner() {
    for deadline_first in [false, true] {
        let mut waits = Tocks::<_, 1>::new();
        let mut deadlines = Deadlines::<_, 1>::new();
        let wait = waits.arm(WaitSetId(1), 5).unwrap();
        let deadline = ObservationDeadline {
            sign: SignId(1),
            registration: deadlines.arm(wait, 40).unwrap(),
            count: 40,
        };
        waits.bind_members(wait, 5, 32);
        waits.bind_deadline(wait, 5, deadline).unwrap();
        let last = Member { wait, index: 31 };
        let timer = Member { wait, index: 32 };
        waits.select_member(last, 5, WaitOutcome::Event).unwrap();
        assert_eq!(deadlines.discover_due(40, 1), 1);
        assert_eq!(waits.expire(wait, 5, deadline, 40), Ok(WaitOutcome::Event));
        let (winner, settled) = waits.decision(wait, 5).unwrap().unwrap();
        assert_eq!(winner.source, Some(31));
        assert!(!settled);
        for index in 0..31 {
            waits.release_member(Member { wait, index }, 5);
        }
        for clear_timer in [deadline_first, !deadline_first] {
            assert_eq!(waits.retire(wait, 5), Err(WaitError::State));
            assert_eq!(waits.decision(wait, 5), Ok(Some((winner, false))));
            if clear_timer {
                deadlines.withdraw(deadline.registration, wait).unwrap();
                waits.clear_deadline(wait, 5, deadline).unwrap();
            } else {
                waits.release_member(last, 5);
            }
            assert_eq!(waits.service_clock(wait, 5), Ok(Some(deadline.sign)));
        }
        assert_eq!(waits.includes(last, 5), Ok(false));
        assert_eq!(waits.includes(timer, 5), Ok(false));
        assert_eq!(waits.decision(wait, 5), Ok(Some((winner, true))));
        waits.retire(wait, 5).unwrap();
        assert_eq!(waits.clock(), None);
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
    assert_eq!(deadlines.check_capacity(), Ok(()));
    assert!(!deadlines.accepts_owner(WaitSetId(2)));
    assert!(deadlines.arm_observation(3, 20, other).is_err());
    let pure_early = deadlines.arm(5, 5).unwrap();
    assert_eq!(deadlines.check_capacity(), Err(DeadlineFailure::Capacity));

    assert_eq!(deadlines.discover_due(10, 2), 2);
    assert_eq!(deadlines.due(), Some((pure_early, 5, 5)));
    deadlines.retire_due(pure_early, 5).unwrap();
    assert_eq!(deadlines.due(), Some((early, 1, 10)));
    deadlines.withdraw(early, 1).unwrap();
    assert_eq!(deadlines.check_capacity(), Ok(()));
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
    assert_eq!(decisions.cancel(first, 1), Ok(WaitOutcome::Cancelled));
    assert_eq!(decisions.clock(), Some(early.sign));
    index.withdraw(early.registration, 1).unwrap();
    decisions.clear_deadline(first, 1, early).unwrap();
    assert_eq!(decisions.clock(), Some(late.sign));
    assert_eq!(
        decisions.bind_deadline(third, 3, other),
        Err(WaitError::Gone)
    );
    assert_eq!(decisions.cancel(second, 2), Ok(WaitOutcome::Cancelled));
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
fn dispatch_wraps_at_the_issued_prefix_and_charges_released_holes() {
    let mut waits = Tocks::<_, 128>::new();
    let owner = WaitSetId(5);
    let first = waits.arm(owner, 11).unwrap();
    for _ in 0..3 {
        assert_eq!(waits.active(None), Some((first, 11)));
    }
    let second = waits.arm(owner, 22).unwrap();
    let third = waits.arm(owner, 33).unwrap();
    waits.unarm(second, 22).unwrap();
    for _ in 0..2 {
        assert_eq!(waits.active(None), Some((first, 11)));
        assert_eq!(waits.active(None), None);
        assert_eq!(waits.active(None), Some((third, 33)));
    }
    let replacement = waits.arm(owner, 44).unwrap();
    assert_eq!(replacement.slot(), second.slot());
    assert_ne!(replacement, second);
    assert_eq!(waits.active(None), Some((first, 11)));
    assert_eq!(waits.active(None), Some((replacement, 44)));
    waits.unarm(third, 33).unwrap();
    waits.unarm(first, 11).unwrap();
    waits.unarm(replacement, 44).unwrap();
    assert_eq!(waits.active(None), None);
}

#[test]
fn cancellation_retains_its_origin_until_the_last_member_leaves() {
    let mut waits = Tocks::<u8, 1>::new();
    for by_source in [false, true] {
        let wait = waits.arm(WaitSetId(7), 5).unwrap();
        waits.bind_members(wait, 5, 1);
        let member = Member { wait, index: 0 };
        assert_eq!(waits.cancel(wait, 6), Err(WaitError::Gone));
        assert_eq!(waits.decision(wait, 5), Ok(None));
        if by_source {
            waits
                .select_member(member, 5, WaitOutcome::Cancelled)
                .unwrap();
        }
        assert_eq!(waits.cancel(wait, 5), Ok(WaitOutcome::Cancelled));
        waits
            .select_member(member, 5, WaitOutcome::Cancelled)
            .unwrap();
        let (result, settled) = waits.decision(wait, 5).unwrap().unwrap();
        assert_eq!(result.outcome, WaitOutcome::Cancelled);
        assert_eq!(result.source, by_source.then_some(0));
        assert!(!settled);
        assert_eq!(waits.retire(wait, 5), Err(WaitError::State));
        waits.release_member(member, 5);
        assert_eq!(waits.unarm(wait, 5), Err(WaitError::State));
        assert_eq!(waits.decision(wait, 5), Ok(Some((result, true))));
        waits.retire(wait, 5).unwrap();
        assert!(!waits.needs_service());
        assert_eq!(waits.decision(wait, 5), Err(WaitError::Gone));
    }
}
