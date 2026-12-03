//! Check the shared Room state, not a fabricated machine departure receipt.

use super::*;
use crate::{
    basis::{
        room::Processors,
        sign::{CompletionWait, Deadlines, Tick, TickArm},
        unit::room_units,
    },
    metal::identity::treaty::Slot,
};
use std::boxed::Box;

fn state() -> RoomState {
    RoomState::new(
        Box::leak(Box::new(Admissions::<4>::new())),
        Box::leak(Box::new(Participants::<2>::new())),
    )
}

#[test]
fn ready_and_participant_identity_are_retained_until_exact_departure() {
    let (_units, [unit, second]) = room_units::<2>();
    let first = ProcessorId::new(1);
    let peer = ProcessorId::new(2);
    let mut state = state();
    state.attach(first).unwrap();
    state.attach(peer).unwrap();
    assert_eq!(state.attach(first), Err(Error::Busy));
    let original = state.participation(first).unwrap();
    assert_eq!(state.check_detach(original, first), Err(Error::State));
    let idle = state.observe_idle(first).unwrap().unwrap();
    let admission = state
        .submit(unit, Processors::Qualified(first, None), Queue::Ordinary)
        .unwrap();
    assert!(idle.changed());
    assert_eq!(state.admission(unit), Some(admission));
    assert!(state.admitted(unit));
    assert_eq!(state.candidate(peer), Ok(None));
    assert_eq!(state.candidate(first), Ok(Some(unit)));
    assert_eq!(state.ready_started(unit, admission), Ok(false));
    assert_eq!(
        state.submit(unit, Processors::Any, Queue::Ordinary),
        Err(Error::Busy)
    );
    let unused = state
        .submit(second, Processors::Any, Queue::Ordinary)
        .unwrap();
    state.withdraw_unstarted(second, unused).unwrap();
    assert!(!state.admitted(second));

    let occupancy = state.occupy(first, unit).unwrap();
    assert_eq!(state.check_occupied(occupancy), Ok(()));
    assert_eq!(state.check_unfunded(occupancy), Ok(()));
    assert_eq!(state.ready_started(unit, admission), Err(Error::Busy));
    assert_eq!(state.commit_leave(occupancy), Err(Error::State));
    assert_eq!(state.begin_stop(unit, false), Err(Error::Busy));
    state
        .request_leave(occupancy, LeaveDestination::Ready)
        .unwrap();
    assert_eq!(
        state.request_leave(occupancy, LeaveDestination::Release),
        Err(Error::Busy)
    );
    assert_eq!(state.begin_detach(original), Ok(Some(occupancy)));
    assert_eq!(state.begin_detach(original), Ok(Some(occupancy)));
    assert_eq!(state.check_detach(original, first), Err(Error::Busy));
    assert_eq!(state.candidate(first), Err(Error::Busy));

    // Exercise only the state transition that production reaches after its
    // original dispatcher has returned a LeaveReceipt.
    state.commit_leave(occupancy).unwrap();
    assert_eq!(state.commit_leave(occupancy), Err(Error::Gone));
    assert_eq!(state.ready_started(unit, admission), Ok(true));
    assert_eq!(state.withdraw_unstarted(unit, admission), Err(Error::Busy));
    assert_eq!(state.begin_detach(original), Ok(None));
    assert_eq!(state.check_detach(original, peer), Err(Error::Gone));
    state.check_detach(original, first).unwrap();
    state.commit_detach(original);
    state.attach(first).unwrap();
    let replacement = state.participation(first).unwrap();
    assert_ne!(replacement, original);
    assert_eq!(state.begin_detach(original), Err(Error::Gone));

    let resumed = state.occupy_recoverable(first, unit).unwrap();
    assert_ne!(resumed, occupancy);
    assert_eq!(resumed.admission(), admission);
    assert_eq!(state.check_occupied(occupancy), Err(Error::Gone));
    state
        .request_leave(resumed, LeaveDestination::Ready)
        .unwrap();
    state.begin_stop(unit, true).unwrap();
    state.commit_leave(resumed).unwrap();
    assert!(!state.admitted(unit));
    let new_admission = state
        .submit(unit, Processors::Any, Queue::Ordinary)
        .unwrap();
    assert_ne!(new_admission, admission);
    assert_eq!(state.withdraw_unstarted(unit, admission), Err(Error::Gone));
    state.cancel_ready(unit).unwrap();
    assert!(!state.admitted(unit));
    assert_eq!(state.begin_stop(unit, false), Ok(()));
}

#[test]
fn waits_require_their_original_occupancy_and_leave_before_settlement() {
    let (_units, [unit]) = room_units::<1>();
    let processor = ProcessorId::new(7);
    let mut state = state();
    state.attach(processor).unwrap();
    let admission = state
        .submit(unit, Processors::Any, Queue::Ordinary)
        .unwrap();
    let first = state.occupy(processor, unit).unwrap();
    let mut deadlines = Deadlines::<Occupancy, 2>::new();
    let tock = deadlines.arm(first, 100).unwrap();
    state
        .request_leave(first, LeaveDestination::Wait(tock))
        .unwrap();
    assert_eq!(state.pure_wait(unit), Ok((first, tock)));
    assert_eq!(state.settle_timeout(first, tock), Err(Error::Busy));
    state.commit_leave(first).unwrap();
    state.settle_timeout(first, tock).unwrap();
    assert_eq!(state.settle_timeout(first, tock), Err(Error::Gone));
    let second = state.occupy(processor, unit).unwrap();
    assert_ne!(first, second);

    let tick = Tick::<1, Occupancy>::new();
    let TickArm::Armed(wait) = tick.state.acquire(|s| s.arm(second)).unwrap().unwrap() else {
        panic!("quiet Tick should accept the original waiter");
    };
    state.check_observation_arm(second).unwrap();
    state
        .request_leave(second, LeaveDestination::Observe(wait))
        .unwrap();
    assert_eq!(state.check_observation_arm(second), Err(Error::Busy));
    assert_eq!(state.observation_wait(unit, admission), Ok((second, wait)));
    state.withdraw_observation(second, wait).unwrap();
    assert_eq!(state.settle_observation(second, wait), Err(Error::Busy));
    state.commit_leave(second).unwrap();
    state.settle_observation(second, wait).unwrap();
    assert!(!state.admitted(unit));

    let admission = state
        .submit(unit, Processors::Any, Queue::Ordinary)
        .unwrap();
    let third = state.occupy(processor, unit).unwrap();
    let completion = CompletionWait::<Occupancy>::new();
    let observed = completion
        .state
        .acquire(|s| {
            let id = s.prepare(Slot::new(0).unwrap()).unwrap();
            s.arm(id, third);
            id
        })
        .unwrap();
    state
        .request_leave(third, LeaveDestination::Unit(observed))
        .unwrap();
    state.withdraw_unit_wait(third, observed).unwrap();
    assert_eq!(state.settle_unit_wait(third, observed), Err(Error::Busy));
    state.commit_leave(third).unwrap();
    state.settle_unit_wait(third, observed).unwrap();
    assert_eq!(state.admission(unit), None);
    assert_eq!(state.withdraw_unstarted(unit, admission), Err(Error::Gone));

    state
        .submit(unit, Processors::Any, Queue::Ordinary)
        .unwrap();
    let fourth = state.occupy(processor, unit).unwrap();
    let tock = deadlines.arm(fourth, 200).unwrap();
    state
        .request_leave(fourth, LeaveDestination::Wait(tock))
        .unwrap();
    state.release_pure_wait(fourth, tock);
    assert_eq!(state.check_occupied(fourth), Ok(()));
    state.commit_leave(fourth).unwrap();
    assert!(!state.admitted(unit));
}
