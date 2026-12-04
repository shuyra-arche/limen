//! Charge and placement settlement uses a single shared logical state.

use super::*;
use crate::{
    basis::{
        room::{Admissions, Participants, Processors, Schedule},
        sign::Sign,
        unit::room_units,
    },
    metal::chrono::treaty::controlled_timing,
};
use std::boxed::Box;

fn millis(n: u64) -> Duration {
    Duration::from_millis(n)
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
        Box::leak(Box::new(Admissions::<2>::new())),
        Box::leak(Box::new(Participants::<2>::new())),
    );
    let position = state.attachment_position(processor).unwrap();
    let fund = FundId {
        room: unit.scope(),
        participant: position,
    };
    let records = Box::leak(Box::new([PeriodRecord::EMPTY, PeriodRecord::EMPTY]));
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
    state.attach_fund(processor, fund, schedule, sign.identity(), records);
    assert_eq!(state.fund(processor, fund).unwrap().sign, sign.identity());
    let key = state.funded_period(processor, fund).unwrap();
    let config = state.fund(processor, fund).unwrap();
    let (opens, shuts) = config.schedule.window(fund, key).unwrap();
    let ceiling = config.schedule.ceiling;
    assert_eq!(clock.count_for(opens), Some(100));
    assert_eq!(clock.count_for(shuts), Some(200));
    assert_eq!(state.funded_candidate(processor, fund, ceiling), Ok(None));
    assert_eq!(state.closed_period(processor, fund, key), Err(Error::Gone));
    let admission = state
        .submit(unit, Processors::Any, Queue::Funded(fund))
        .unwrap();
    let (stale, period) = state
        .funded_candidate(processor, fund, ceiling)
        .unwrap()
        .unwrap();
    assert_eq!((stale.unit(), period), (unit, key));
    state.withdraw_unstarted(unit, admission).unwrap();
    state
        .submit(unit, Processors::Any, Queue::Funded(fund))
        .unwrap();
    assert_eq!(
        state.occupy_funded(fund, stale, key, ceiling),
        Err(Error::Busy)
    );
    let (candidate, _) = state
        .funded_candidate(processor, fund, ceiling)
        .unwrap()
        .unwrap();
    let first = state.occupy_funded(fund, candidate, key, ceiling).unwrap();
    assert_eq!(state.check_funded(fund, first), Ok(()));
    assert_eq!(
        state.retiring_stack(processor, fund, first),
        Err(Error::Busy)
    );
    state.begin_fund_detach(fund).unwrap();
    state.begin_fund_detach(fund).unwrap();
    assert_eq!(state.check_fund_detach(processor, fund), Err(Error::Busy));
    assert_eq!(
        state.submit(late, Processors::Any, Queue::Funded(fund)),
        Err(Error::State)
    );

    assert_eq!(state.check_unfunded(first), Err(Error::Unsupported));
    assert_eq!(state.advance_period(processor, fund, key), Err(Error::Busy));

    // A rejected logical settlement must not acknowledge either placement or
    // charge. Only native code qualifies actual Leave and Meter evidence.
    let slot = state.funded_departure(fund, first).unwrap();
    assert_eq!(
        state.commit_funded(
            first,
            slot,
            DurationBounds {
                minimum: millis(4),
                maximum: millis(3)
            },
            Departure::Unused,
            Some(LeaveDestination::Ready),
        ),
        Err(Error::Timing)
    );
    assert_eq!(
        state.commit_funded(
            first,
            slot,
            DurationBounds {
                minimum: millis(3),
                maximum: millis(4)
            },
            Departure::Deadline,
            Some(LeaveDestination::Release)
        ),
        Err(Error::State)
    );
    let unused = DurationBounds {
        minimum: Duration::ZERO,
        maximum: Duration::ZERO,
    };
    assert_eq!(
        state.commit_funded(
            first,
            slot,
            unused,
            Departure::Unused,
            Some(LeaveDestination::Release)
        ),
        Err(Error::State)
    );
    assert_eq!(state.check_occupied(first), Ok(()));
    let settled = state
        .commit_funded(
            first,
            slot,
            unused,
            Departure::Unused,
            Some(LeaveDestination::Ready),
        )
        .unwrap();
    assert_eq!(settled.free, millis(100));
    assert_eq!(settled.spent, Duration::ZERO);
    assert_eq!(state.funded_departure(fund, first), Err(Error::Gone));
    assert_eq!(
        state.retiring_stack(processor, fund, first),
        Ok(FundedStack::Unentered)
    );

    let (candidate, _) = state
        .funded_candidate(processor, fund, ceiling)
        .unwrap()
        .unwrap();
    let next = state.occupy_funded(fund, candidate, key, ceiling).unwrap();
    assert_ne!(next, first);
    let slot = state.funded_departure(fund, next).unwrap();
    let tock = sign
        .deadlines
        .acquire(|deadlines| deadlines.arm(next, 180))
        .unwrap()
        .unwrap();
    state
        .request_leave(next, LeaveDestination::Wait(tock))
        .unwrap();
    let evidence = DurationBounds {
        minimum: millis(10),
        maximum: millis(12),
    };
    let settled = state
        .commit_funded(next, slot, evidence, Departure::Deadline, None)
        .unwrap();
    assert_eq!(settled.free, millis(88));
    assert_eq!(settled.spent, millis(12));
    assert_eq!(state.funded_candidate(processor, fund, ceiling), Ok(None));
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
    // An unused machine entry leaves the previous cooperative or IRQ stack
    // intact. Only the new, settled occupancy identifies its successor Ready.
    for (departure, stack) in [
        (Departure::Unused, FundedStack::Deadline),
        (Departure::Interrupted, FundedStack::Interrupted),
        (Departure::Unused, FundedStack::Interrupted),
    ] {
        let (candidate, _) = state
            .funded_candidate(processor, fund, ceiling)
            .unwrap()
            .unwrap();
        let original = state.occupy_funded(fund, candidate, key, ceiling).unwrap();
        let slot = state.funded_departure(fund, original).unwrap();
        assert_eq!(
            state.retiring_stack(processor, fund, original),
            Err(Error::Busy)
        );
        state
            .commit_funded(
                original,
                slot,
                unused,
                departure,
                Some(LeaveDestination::Ready),
            )
            .unwrap();
        assert_eq!(state.retiring_stack(processor, fund, original), Ok(stack));
        assert_eq!(
            state.retiring_stack(ProcessorId::new(0), fund, original),
            Err(Error::Gone)
        );
    }
    let closed = state.advance_period(processor, fund, key).unwrap();
    assert_eq!(closed.spent, millis(12));
    assert_eq!(state.closed_period(processor, fund, key), Ok(closed));
    let last = state.funded_period(processor, fund).unwrap();
    assert_ne!(key, last);
    let (candidate, _) = state
        .funded_candidate(processor, fund, ceiling)
        .unwrap()
        .unwrap();
    assert_eq!(
        state.occupy_funded(fund, candidate, key, ceiling),
        Err(Error::Gone)
    );

    let final_occupancy = state.occupy_funded(fund, candidate, last, ceiling).unwrap();
    let slot = state.funded_departure(fund, final_occupancy).unwrap();
    let evidence = DurationBounds {
        minimum: millis(25),
        maximum: millis(35),
    };
    let settled = state
        .commit_funded(
            final_occupancy,
            slot,
            evidence,
            Departure::Returned,
            Some(LeaveDestination::Release),
        )
        .unwrap();
    assert_eq!(settled.spent, millis(35));
    assert_eq!(settled.excess, millis(5));
    assert!(!state.admitted(unit));
    let final_period = state.advance_period(processor, fund, last).unwrap();
    assert_eq!(final_period.excess, millis(5));
    assert_eq!(state.closed_period(processor, fund, last), Ok(final_period));
    assert_eq!(state.funded_period(processor, fund), Err(Error::Gone));
    let retired = state.detach_fund(processor, fund).unwrap();
    assert_eq!(retired[0].settlement(), Some(closed));
    assert_eq!(retired[1].settlement(), Some(final_period));
    state.attach(processor).unwrap();
    assert_eq!(state.begin_fund_detach(fund), Err(Error::Gone));
    assert_eq!(
        state.submit(late, Processors::Any, Queue::Funded(fund)),
        Err(Error::Gone)
    );
}
