//! Charge and placement settlement uses a single shared logical state.

use super::*;
use std::boxed::Box;
use {
    crate::basis::{
        room::{Admissions, LeaveDestination, Participants, Processors, Schedule},
        sign::Sign,
        unit::room_units,
    },
    metal::chrono::treaty::DurationBounds,
};

fn millis(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn settle(
    state: &mut RoomState,
    fund: FundId,
    occupancy: Occupancy,
    evidence: DurationBounds,
    departure: FundedDeparture,
) -> Result<ChargeSettlement, Error> {
    let (slot, original) = state.funded_departure(fund, occupancy)?;
    let settlement = original.settlement(occupancy, evidence)?;
    state.commit_funded(slot, settlement, departure)
}

#[test]
fn funded_departure_preserves_charge_until_the_exact_occupancy_can_settle() {
    let (_units, [unit, late]) = room_units::<2>();
    let processor = ProcessorId::new(1);
    let timing = controlled_timing(processor);
    let clock = timing.clock();
    let sign = Sign::<2, Occupancy>::new(clock);
    assert_eq!(sign.clock.processor(), processor.get());
    let mut state = RoomState::new(
        unit.scope(),
        Box::leak(Box::new(Admissions::<2>::new())),
        Box::leak(Box::new(Participants::<2>::new())),
    );
    let fund = state.fund_position(processor).unwrap();
    let records = Box::leak(Box::new([None, None]));
    assert!(
        Schedule::new(
            &timing,
            clock.deadline(100),
            clock.deadline(200),
            millis(20),
            millis(30),
            records
        )
        .is_none()
    );
    let schedule = Schedule::new(
        &timing,
        clock.deadline(100),
        clock.deadline(200),
        millis(100),
        millis(30),
        records,
    )
    .unwrap();
    assert_eq!(schedule.closes(), 300);
    state.attach_fund(processor, fund, schedule, sign.identity(), records, None);
    assert_eq!(state.fund(processor, fund).unwrap().sign, sign.identity());
    let key = state.funded_period(processor, fund).unwrap();
    let config = state.fund(processor, fund).unwrap();
    let (opens, shuts) = config.schedule.window(fund, key).unwrap();
    assert_eq!(clock.count_for(opens), Some(100));
    assert_eq!(clock.count_for(shuts), Some(200));
    assert!(state.funded_candidate(processor, fund).unwrap().is_none());
    assert_eq!(state.closed_period(processor, fund, key), Err(Error::Gone));
    let admission = state.submit(unit, Processors::Any, Some(fund)).unwrap();
    let stale = state.funded_candidate(processor, fund).unwrap().unwrap();
    assert_eq!((stale.ready().unit(), stale.period), (unit, key));
    assert_eq!(stale.ceiling(), millis(30));
    assert_eq!(stale.closes(), 300);
    state.withdraw_unstarted(unit, admission).unwrap();
    state.submit(unit, Processors::Any, Some(fund)).unwrap();
    assert_eq!(state.occupy_funded(&stale), Err(Error::Busy));
    let candidate = state.funded_candidate(processor, fund).unwrap().unwrap();
    let first = state.occupy_funded(&candidate).unwrap();
    assert_eq!(state.check_funded(fund, first), Ok(()));
    assert_eq!(
        state.retiring_stack(processor, fund, first),
        Err(Error::Busy)
    );
    state.begin_fund_detach(fund).unwrap();
    state.begin_fund_detach(fund).unwrap();
    assert_eq!(state.check_fund_detach(processor, fund), Err(Error::Busy));
    assert_eq!(
        state.submit(late, Processors::Any, Some(fund)),
        Err(Error::State)
    );

    assert_eq!(state.check_unfunded(first), Err(Error::Unsupported));
    assert_eq!(state.arm_prepared(first), Err(Error::Unsupported));
    assert_eq!(state.withdraw_prepared(first), Err(Error::Unsupported));
    assert_eq!(state.advance_period(processor, fund, key), Err(Error::Busy));

    // A rejected logical settlement must not acknowledge either placement or
    // charge. Only native code qualifies actual Leave and Meter evidence.
    assert_eq!(
        settle(
            &mut state,
            fund,
            first,
            DurationBounds {
                minimum: millis(4),
                maximum: millis(3)
            },
            FundedDeparture::PublishedWait,
        ),
        Err(Error::Timing)
    );
    let unused = DurationBounds {
        minimum: Duration::ZERO,
        maximum: Duration::ZERO,
    };
    assert_eq!(
        settle(
            &mut state,
            fund,
            first,
            unused,
            FundedDeparture::PublishedWait
        ),
        Err(Error::State)
    );
    assert_eq!(state.check_occupied(first), Ok(()));
    let settled = settle(&mut state, fund, first, unused, FundedDeparture::Unused).unwrap();
    assert_eq!(settled.free, millis(100));
    assert_eq!(settled.spent, Duration::ZERO);
    assert!(matches!(
        state.funded_departure(fund, first),
        Err(Error::Gone)
    ));
    assert_eq!(
        state.retiring_stack(processor, fund, first),
        Ok(FundedStack::Unentered)
    );

    let candidate = state.funded_candidate(processor, fund).unwrap().unwrap();
    let next = state.occupy_funded(&candidate).unwrap();
    assert_ne!(next, first);
    let tock = sign
        .deadlines
        .acquire(|deadlines| deadlines.arm(next, 180))
        .unwrap()
        .unwrap();
    state
        .request_leave(next, LeaveDestination::wait(tock))
        .unwrap();
    let evidence = DurationBounds {
        minimum: millis(10),
        maximum: millis(12),
    };
    // A deferred registration cannot replace the already published Wait.
    assert_eq!(
        settle(
            &mut state,
            fund,
            next,
            evidence,
            FundedDeparture::DeferredReady
        ),
        Err(Error::Busy)
    );
    assert_eq!(state.check_occupied(next), Ok(()));
    let settled = settle(
        &mut state,
        fund,
        next,
        evidence,
        FundedDeparture::PublishedWait,
    )
    .unwrap();
    assert_eq!(settled.free, millis(88));
    assert_eq!(settled.spent, millis(12));
    assert!(state.funded_candidate(processor, fund).unwrap().is_none());
    assert_eq!(
        state.retiring_stack(processor, fund, next),
        Err(Error::Busy)
    );
    state.settle_timeout(next, tock).unwrap();
    assert_eq!(
        state.retiring_stack(processor, fund, first),
        Err(Error::Gone)
    );
    assert_eq!(
        state.retiring_stack(processor, fund, next),
        Ok(FundedStack::Deadline)
    );
    // A dispatcher-side registration publishes a new Wait only after the
    // original occupancy has accepted its charge settlement.
    let candidate = state.funded_candidate(processor, fund).unwrap().unwrap();
    let deferred = state.occupy_funded(&candidate).unwrap();
    let registration = sign
        .deadlines
        .acquire(|deadlines| deadlines.arm(deferred, 180))
        .unwrap()
        .unwrap();
    settle(
        &mut state,
        fund,
        deferred,
        unused,
        FundedDeparture::DeferredWait(registration),
    )
    .unwrap();
    assert!(state.funded_candidate(processor, fund).unwrap().is_none());
    assert_eq!(
        state.retiring_stack(processor, fund, deferred),
        Err(Error::Busy)
    );
    state.settle_timeout(deferred, registration).unwrap();
    assert_eq!(
        state.retiring_stack(processor, fund, deferred),
        Ok(FundedStack::Deadline)
    );
    // An unused machine entry leaves the previous cooperative or IRQ stack
    // intact. Only the new, settled occupancy identifies its successor Ready.
    for (departure, stack) in [
        (FundedDeparture::DeferredReady, FundedStack::Deadline),
        (FundedDeparture::Unused, FundedStack::Deadline),
        (FundedDeparture::Interrupted, FundedStack::Interrupted),
        (FundedDeparture::Unused, FundedStack::Interrupted),
    ] {
        let candidate = state.funded_candidate(processor, fund).unwrap().unwrap();
        let original = state.occupy_funded(&candidate).unwrap();
        assert_eq!(
            state.retiring_stack(processor, fund, original),
            Err(Error::Busy)
        );
        settle(&mut state, fund, original, unused, departure).unwrap();
        assert_eq!(state.retiring_stack(processor, fund, original), Ok(stack));
        assert_eq!(
            state.retiring_stack(ProcessorId::new(0), fund, original),
            Err(Error::Gone)
        );
    }
    // Hold a real nomination across the boundary. Its Ready entry survives,
    // but the old Period must never debit the successor's quota.
    let previous = state.funded_candidate(processor, fund).unwrap().unwrap();
    let closed = state.advance_period(processor, fund, key).unwrap();
    assert_eq!(closed.spent, millis(12));
    assert_eq!(state.closed_period(processor, fund, key), Ok(closed));
    let last = state.funded_period(processor, fund).unwrap();
    assert_ne!(key, last);
    assert_eq!(state.occupy_funded(&previous), Err(Error::Gone));
    let candidate = state.funded_candidate(processor, fund).unwrap().unwrap();
    assert_eq!(candidate.period, last);
    let (opens, shuts) = candidate.window();
    assert_eq!(clock.count_for(opens), Some(200));
    assert_eq!(clock.count_for(shuts), Some(300));
    let final_occupancy = state.occupy_funded(&candidate).unwrap();
    let evidence = DurationBounds {
        minimum: millis(25),
        maximum: millis(35),
    };
    let settled = settle(
        &mut state,
        fund,
        final_occupancy,
        evidence,
        FundedDeparture::Returned,
    )
    .unwrap();
    assert_eq!(settled.period, last);
    assert_eq!(settled.free, millis(70));
    assert_eq!(settled.spent, millis(35));
    assert_eq!(settled.excess, millis(5));
    assert!(!state.admitted(unit));
    let final_period = state.advance_period(processor, fund, last).unwrap();
    assert_eq!(final_period.excess, millis(5));
    assert_eq!(state.closed_period(processor, fund, last), Ok(final_period));
    assert_eq!(state.funded_period(processor, fund), Err(Error::Gone));
    let retired = state.detach_fund(processor, fund).unwrap();
    assert_eq!(retired[0], Some(closed));
    assert_eq!(retired[1], Some(final_period));
    state.attach(processor).unwrap();
    assert_eq!(state.begin_fund_detach(fund), Err(Error::Gone));
    assert_eq!(
        state.submit(late, Processors::Any, Some(fund)),
        Err(Error::Gone)
    );
}

#[test]
fn discovery_neither_reserves_credit_nor_bypasses_the_next_budget_check() {
    let (_, [unit]) = room_units::<1>();
    let processor = ProcessorId::new(1);
    let timing = controlled_timing(processor);
    let clock = timing.clock();
    let sign = Sign::<1, Occupancy>::new(clock);
    let mut state = RoomState::new(
        unit.scope(),
        Box::leak(Box::new(Admissions::<1>::new())),
        Box::leak(Box::new(Participants::<1>::new())),
    );
    let fund = state.fund_position(processor).unwrap();
    let records = Box::leak(Box::new([None]));
    let schedule = Schedule::new(
        &timing,
        clock.deadline(100),
        clock.deadline(200),
        millis(50),
        millis(30),
        records,
    )
    .unwrap();
    state.attach_fund(processor, fund, schedule, sign.identity(), records, None);
    state.submit(unit, Processors::Any, Some(fund)).unwrap();

    // Both proposals fit individually. Only the actual occupancy is charged.
    let earlier = state.funded_candidate(processor, fund).unwrap().unwrap();
    let current = state.funded_candidate(processor, fund).unwrap().unwrap();
    assert_eq!(earlier.ready(), current.ready());
    let period = current.period;
    let occupancy = state.occupy_funded(&current).unwrap();
    assert_eq!(state.occupy_funded(&current), Err(Error::Busy));
    let evidence = DurationBounds {
        minimum: millis(25),
        maximum: millis(25),
    };
    let result = settle(
        &mut state,
        fund,
        occupancy,
        evidence,
        FundedDeparture::Interrupted,
    )
    .unwrap();
    assert_eq!(result.free, millis(25));

    // Budget is checked before the final FIFO comparison, even for an
    // earlier nomination of the same Unit in the same Period.
    assert_eq!(state.occupy_funded(&earlier), Err(Error::Budget));
    assert!(matches!(
        state.funded_candidate(processor, fund),
        Err(Error::Budget)
    ));
    let closed = state.advance_period(processor, fund, period).unwrap();
    assert_eq!((closed.spent, closed.free), (millis(25), millis(25)));
}

#[test]
fn distinct_funds_have_independent_fifo_and_retirement() {
    let (_, [ordinary, first, second, successor]) = room_units::<4>();
    let ordinary_processor = ProcessorId::new(1);
    let first_processor = ProcessorId::new(2);
    let second_processor = ProcessorId::new(3);
    let first_timing = controlled_timing(first_processor);
    let second_timing = controlled_timing(second_processor);
    let first_clock = first_timing.clock();
    let second_clock = second_timing.clock();
    let first_sign = Sign::<2, Occupancy>::new(first_clock);
    let second_sign = Sign::<2, Occupancy>::new(second_clock);
    let mut state = RoomState::new(
        first.scope(),
        Box::leak(Box::new(Admissions::<4>::new())),
        Box::leak(Box::new(Participants::<3>::new())),
    );
    state.attach(ordinary_processor).unwrap();
    let first_id = state.fund_position(first_processor).unwrap();
    let first_records = Box::leak(Box::new([None]));
    let first_schedule = Schedule::new(
        &first_timing,
        first_clock.deadline(100),
        first_clock.deadline(200),
        millis(100),
        millis(30),
        first_records,
    )
    .unwrap();
    state.attach_fund(
        first_processor,
        first_id,
        first_schedule,
        first_sign.identity(),
        first_records,
        None,
    );
    let second_id = state.fund_position(second_processor).unwrap();
    let second_records = Box::leak(Box::new([None]));
    let second_schedule = Schedule::new(
        &second_timing,
        second_clock.deadline(100),
        second_clock.deadline(200),
        millis(100),
        millis(30),
        second_records,
    )
    .unwrap();
    state.attach_fund(
        second_processor,
        second_id,
        second_schedule,
        second_sign.identity(),
        second_records,
        None,
    );

    // Same slot and round under another owner do not select this FIFO.
    let (_foreign_units, [foreign]) = room_units::<1>();
    let mut other = RoomState::new(
        foreign.scope(),
        Box::leak(Box::new(Admissions::<1>::new())),
        Box::leak(Box::new(Participants::<2>::new())),
    );
    other.attach(ordinary_processor).unwrap();
    let alien = other.fund_position(first_processor).unwrap();
    assert_eq!(alien.participant, first_id.participant);
    assert_ne!(alien, first_id);
    assert_eq!(
        state.submit(first, Processors::Any, Some(alien)),
        Err(Error::Gone)
    );
    assert_eq!(
        state.funded_period(first_processor, alien),
        Err(Error::Gone)
    );
    assert_eq!(
        state.funded_period(second_processor, first_id),
        Err(Error::Gone)
    );
    assert_eq!(state.candidate(first_processor), Err(Error::Unsupported));
    assert_eq!(
        state.begin_detach(first_id.participant),
        Err(Error::Unsupported)
    );

    let first_admission = state
        .submit(first, Processors::Any, Some(first_id))
        .unwrap();
    state.submit(ordinary, Processors::Any, None).unwrap();
    let second_admission = state
        .submit(second, Processors::Any, Some(second_id))
        .unwrap();
    let successor_admission = state
        .submit(successor, Processors::Any, Some(first_id))
        .unwrap();
    assert_eq!(state.candidate(ordinary_processor), Ok(Some(ordinary)));
    let candidate = |state: &RoomState, processor, fund| {
        state
            .funded_candidate(processor, fund)
            .unwrap()
            .map(|candidate| candidate.ready().unit())
    };
    assert_eq!(candidate(&state, first_processor, first_id), Some(first));
    assert_eq!(candidate(&state, second_processor, second_id), Some(second));
    state.begin_fund_detach(first_id).unwrap();
    // Closing funding rejects new admissions but does not close the
    // participant or discharge the two existing admissions.
    assert_eq!(candidate(&state, first_processor, first_id), Some(first));
    assert_eq!(
        state.check_fund_detach(first_processor, first_id),
        Err(Error::Busy)
    );
    state.withdraw_unstarted(first, first_admission).unwrap();
    assert_eq!(
        candidate(&state, first_processor, first_id),
        Some(successor)
    );
    assert_eq!(
        state.submit(first, Processors::Any, Some(first_id)),
        Err(Error::State)
    );
    state
        .withdraw_unstarted(successor, successor_admission)
        .unwrap();
    assert_eq!(candidate(&state, first_processor, first_id), None);
    state.detach_fund(first_processor, first_id).unwrap();
    state.attach(first_processor).unwrap();
    assert_eq!(state.begin_fund_detach(first_id), Err(Error::Gone));
    assert_eq!(
        state.funded_period(first_processor, first_id),
        Err(Error::Gone)
    );
    assert_eq!(state.candidate(first_processor), Ok(Some(ordinary)));
    assert_eq!(candidate(&state, second_processor, second_id), Some(second));
    assert_eq!(state.candidate(ordinary_processor), Ok(Some(ordinary)));
    state.withdraw_unstarted(second, second_admission).unwrap();
    state.begin_fund_detach(second_id).unwrap();
    state.detach_fund(second_processor, second_id).unwrap();
}

fn controlled_timing(processor: ProcessorId) -> metal::chrono::treaty::LocalTiming<'static> {
    use core::num::NonZeroU64;
    use metal::chrono::{
        Register,
        treaty::{Clock, LocalTiming, TimingBounds},
    };
    struct Fixed;
    unsafe impl Register for Fixed {
        type Description<'a> = NonZeroU64;
        type Failure = ();
        unsafe fn frequency(hz: &NonZeroU64) -> Result<NonZeroU64, ()> {
            Ok(*hz)
        }
        unsafe fn read() -> u64 {
            12
        }
    }
    let hz = NonZeroU64::new(1_000).unwrap();
    let clock = Box::leak(Box::new(
        unsafe { Clock::from_register::<Fixed>(processor, &hz) }.unwrap(),
    ));
    let sample = unsafe { clock.sample_at(processor) }.unwrap();
    unsafe {
        LocalTiming::admit_observed(
            clock,
            TimingBounds {
                minimum_hertz: hz,
                maximum_hertz: hz,
                count_error: 0,
                valid: 0..=10_000,
            },
            sample,
        )
    }
    .unwrap()
}

#[test]
fn the_active_pair_alone_retains_the_exact_debit_until_original_settlement() {
    let (_, [unit]) = room_units::<1>();
    let processor = ProcessorId::new(1);
    let timing = controlled_timing(processor);
    let clock = timing.clock();
    let sign = Sign::<1, Occupancy>::new(clock);
    let schedule = |records: &[Option<PeriodSettlement>]| {
        Schedule::new(
            &timing,
            clock.deadline(100),
            clock.deadline(200),
            millis(100),
            millis(30),
            records,
        )
    };
    assert!(schedule(&[]).is_none());
    for bill in [0_u64, 1, 29, 30, 31, 65, 101] {
        let mut state = RoomState::new(
            unit.scope(),
            Box::leak(Box::new(Admissions::<1>::new())),
            Box::leak(Box::new(Participants::<1>::new())),
        );
        let fund = state.fund_position(processor).unwrap();
        let records = Box::leak(Box::new([None; 2]));
        let original = schedule(records).unwrap();
        state.attach_fund(processor, fund, original, sign.identity(), records, None);
        state.submit(unit, Processors::Any, Some(fund)).unwrap();
        let first = state.funded_candidate(processor, fund).unwrap().unwrap();
        let prior = state.occupy_funded(&first).unwrap();
        let bounds = |n| DurationBounds {
            minimum: Duration::ZERO,
            maximum: millis(n),
        };
        let departure = FundedDeparture::Interrupted;
        settle(&mut state, fund, prior, bounds(7), departure).unwrap();
        let next = state.funded_candidate(processor, fund).unwrap().unwrap();
        let active = state.occupy_funded(&next).unwrap();
        assert_eq!(prior.admission(), active.admission());
        assert_ne!(prior, active);
        let account = |state: &RoomState| {
            *state
                .fund(processor, fund)
                .unwrap()
                .current_period()
                .unwrap()
        };
        let debited = account(&state);
        assert_eq!((debited.spent, debited.free), (millis(7), millis(63)));
        assert_eq!(debited.period, first.period);
        // An old receipt for the same participant, window and slot cannot
        // refund the new charge, even with the very same ceiling.
        assert_eq!(
            settle(&mut state, fund, prior, bounds(bill), departure),
            Err(Error::Gone)
        );
        assert_eq!(
            state.advance_period(processor, fund, next.period),
            Err(Error::Busy)
        );
        assert_eq!(state.withdraw_prepared(active), Err(Error::Unsupported));
        assert_eq!(account(&state), debited);
        let result = settle(&mut state, fund, active, bounds(bill), departure).unwrap();
        assert_eq!(result.occupancy, active);
        assert_eq!(result.spent, millis(7 + bill));
        assert_eq!(result.free, millis(63 + 30_u64.saturating_sub(bill)));
        assert_eq!(result.excess, millis(bill.saturating_sub(30)));
        assert_eq!(result.spent + result.free, millis(100) + result.excess);
        assert_eq!(
            settle(&mut state, fund, active, bounds(bill), departure),
            Err(Error::Gone)
        );
        let final_account = account(&state);
        let closed = state.advance_period(processor, fund, next.period);
        if bill > 30 {
            assert_eq!(closed, Err(Error::Budget));
            assert_eq!(account(&state), final_account);
        } else {
            assert_eq!(closed, Ok(final_account));
            assert_eq!(account(&state).free, millis(100));
            assert_eq!(
                state.closed_period(processor, fund, next.period),
                Ok(final_account)
            );
            assert_eq!(state.occupy_funded(&next), Err(Error::Gone));
        }
        // Even a syntactically valid returned balance is not empty supply.
        assert!(schedule(&[None, Some(final_account)]).is_none());
    }
}
