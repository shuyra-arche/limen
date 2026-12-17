//! Check the shared Room state, not a fabricated machine departure receipt.

use super::*;
use crate::basis::{
    sign::{Deadlines, Tocks, WaitSetId},
    unit::{TEST_SEAL, UnitId, room_units},
};
use core::num::NonZeroU64;
use metal::processor::treaty::ProcessorId;
use std::boxed::Box;

fn state(unit: UnitId) -> RoomState {
    RoomState::new(
        unit.scope(),
        Box::leak(Box::new(Admissions::<4>::new())),
        Box::leak(Box::new(Participants::<2>::new())),
    )
}

fn dispatch(state: &mut RoomState, processor: ProcessorId, expected: UnitId) -> Occupancy {
    let candidate = state.nominate(processor).unwrap().unwrap();
    assert_eq!(candidate.unit(), expected);
    state.occupy_candidate(candidate, false).unwrap()
}

#[test]
fn end_park_survives_stop_and_requires_its_own_settlement() {
    let (_units, [unit]) = room_units::<1>();
    let processor = ProcessorId::new(1);
    let mut state = state(unit);
    state.attach(processor).unwrap();
    let participant = state.participation(processor).unwrap();
    let admission = state
        .submit(unit, Processors::Any, Class::Ordinary)
        .unwrap();
    let original = dispatch(&mut state, processor, unit);
    assert_eq!(state.end_parked(original), Ok(false));
    assert_eq!(
        state.accept_leave(PreparedLeave::exit(TEST_SEAL, original, |_| ())),
        Ok(())
    );
    assert_eq!(
        state.accept_leave(PreparedLeave::exit(TEST_SEAL, original, |_| ())),
        Err(Error::Busy)
    );
    assert_eq!(state.check_continuing(original), Err(Error::Busy));
    assert_eq!(
        state.request_leave(original, LeaveDestination::RELEASE),
        Err(Error::Busy)
    );
    assert_eq!(state.begin_stop(unit, true), Ok(()));
    assert_eq!(state.begin_detach(participant), Ok(Some(original)));
    assert_eq!(state.end_parked(original), Ok(true));
    assert_eq!(state.commit_leave(original), Err(Error::Busy));
    assert_eq!(state.admission(unit), Some(admission));
    assert_eq!(state.check_occupied(original), Ok(()));
}

#[test]
fn ready_and_participant_identity_are_retained_until_exact_departure() {
    let (_units, [unit, second]) = room_units::<2>();
    let first = ProcessorId::new(1);
    let peer = ProcessorId::new(2);
    let mut state = state(unit);
    state.attach(first).unwrap();
    state.attach(peer).unwrap();
    assert_eq!(state.attach(first), Err(Error::Busy));
    let original = state.participation(first).unwrap();
    assert_eq!(state.check_detach(original, first), Err(Error::State));
    let idle = state.observe_idle(first).unwrap().unwrap();
    let admission = state
        .submit(unit, Processors::Qualified(first, None), Class::Ordinary)
        .unwrap();
    assert!(idle.changed());
    assert_eq!(state.admission(unit), Some(admission));
    assert!(state.admitted(unit));
    assert_eq!(state.candidate(peer), Ok(None));
    assert_eq!(state.candidate(first), Ok(Some(unit)));
    assert_eq!(state.ready_started(unit, admission), Ok(false));
    assert_eq!(
        state.submit(unit, Processors::Any, Class::Ordinary),
        Err(Error::Busy)
    );
    let unused = state
        .submit(second, Processors::Any, Class::Ordinary)
        .unwrap();
    state.withdraw_unstarted(second, unused).unwrap();
    assert!(!state.admitted(second));

    let occupancy = dispatch(&mut state, first, unit);
    assert_eq!(state.check_occupied(occupancy), Ok(()));
    assert_eq!(state.check_ready_after(occupancy), Err(Error::Busy));
    assert_eq!(state.check_unfunded(occupancy), Ok(()));
    assert_eq!(state.ready_started(unit, admission), Err(Error::Busy));
    assert_eq!(state.commit_leave(occupancy), Err(Error::State));
    assert_eq!(state.begin_stop(unit, false), Err(Error::Busy));
    state
        .request_leave(occupancy, LeaveDestination::READY)
        .unwrap();
    assert_eq!(
        state.request_leave(occupancy, LeaveDestination::RELEASE),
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
    assert!(state.check_ready_after(occupancy).is_ok());
    assert_eq!(state.withdraw_unstarted(unit, admission), Err(Error::Busy));
    assert_eq!(state.begin_detach(original), Ok(None));
    assert_eq!(state.check_detach(original, peer), Err(Error::Gone));
    state.check_detach(original, first).unwrap();
    state.commit_detach(original);
    state.attach(first).unwrap();
    let replacement = state.participation(first).unwrap();
    assert_ne!(replacement, original);
    assert_eq!(state.begin_detach(original), Err(Error::Gone));

    let candidate = state.nominate(first).unwrap().unwrap();
    assert_eq!(candidate.unit(), unit);
    let resumed = state.occupy_candidate(candidate, true).unwrap();
    assert_ne!(resumed, occupancy);
    assert_eq!(resumed.admission(), admission);
    assert_eq!(state.check_occupied(occupancy), Err(Error::Gone));
    state
        .request_leave(resumed, LeaveDestination::READY)
        .unwrap();
    state.begin_stop(unit, true).unwrap();
    state.commit_leave(resumed).unwrap();
    assert!(!state.admitted(unit));
    let new_admission = state
        .submit(unit, Processors::Any, Class::Ordinary)
        .unwrap();
    assert_ne!(new_admission, admission);
    assert_eq!(state.withdraw_unstarted(unit, admission), Err(Error::Gone));
    state.cancel_ready(unit).unwrap();
    assert!(!state.admitted(unit));
    assert_eq!(state.begin_stop(unit, false), Ok(()));
}

#[test]
fn ordinary_paired_admission_never_nominates_a_third_participant() {
    let (_units, [unit]) = room_units::<1>();
    let mut room = RoomState::new(
        unit.scope(),
        Box::leak(Box::new(Admissions::<1>::new())),
        Box::leak(Box::new(Participants::<3>::new())),
    );
    let [a, b, other] = [1, 2, 3].map(ProcessorId::new);
    for processor in [a, b, other] {
        room.attach(processor).unwrap();
    }
    let admission = room
        .submit(unit, Processors::Qualified(a, Some(b)), Class::Ordinary)
        .unwrap();
    assert_eq!(room.candidate(other), Ok(None));
    let first = dispatch(&mut room, a, unit);
    room.request_leave(first, LeaveDestination::READY).unwrap();
    assert_eq!(room.candidate(b), Ok(None));
    room.commit_leave(first).unwrap();
    assert_eq!(room.candidate(other), Ok(None));
    let second = dispatch(&mut room, b, unit);
    assert_eq!(second.admission(), admission);
    assert_eq!(room.check_occupied(first), Err(Error::Gone));
}

#[test]
fn recoverable_dispatch_reserves_the_next_occupancy_before_running() {
    let (_units, [unit]) = room_units::<1>();
    let processor = ProcessorId::new(1);
    let mut state = state(unit);
    state.attach(processor).unwrap();
    state
        .submit(unit, Processors::Any, Class::Ordinary)
        .unwrap();
    let slot = state.unit_slot(unit).unwrap();
    let Placement::Ready(ready) = &mut state.admissions.get_mut(slot).placement else {
        panic!("original Ready");
    };
    ready.id = OccupancyId(NonZeroU64::MAX);

    let candidate = state.nominate(processor).unwrap().unwrap();
    assert_eq!(
        state.prepare_occupancy(candidate),
        Err(Error::IdentityExhausted)
    );
    assert_eq!(
        state.occupy_candidate(candidate, true),
        Err(Error::IdentityExhausted)
    );
    assert_eq!(state.nominate(processor).unwrap(), Some(candidate));
    let occupancy = state.occupy_candidate(candidate, false).unwrap();
    let deadline = Deadlines::<Occupancy, 1>::new()
        .arm(occupancy, 100)
        .unwrap();
    let observation = Tocks::<_, 1>::new().arm(WaitSetId(1), occupancy).unwrap();
    for destination in [
        LeaveDestination::READY,
        LeaveDestination::wait(deadline),
        LeaveDestination::observe(observation),
    ] {
        assert_eq!(
            state.request_leave(occupancy, destination),
            Err(Error::IdentityExhausted)
        );
    }
    state
        .request_leave(occupancy, LeaveDestination::RELEASE)
        .unwrap();
    state.commit_leave(occupancy).unwrap();
}

#[test]
fn waits_require_their_original_occupancy_and_leave_before_settlement() {
    let (_units, [unit]) = room_units::<1>();
    let processor = ProcessorId::new(7);
    let mut state = state(unit);
    state.attach(processor).unwrap();
    let admission = state
        .submit(unit, Processors::Any, Class::Ordinary)
        .unwrap();
    let first = dispatch(&mut state, processor, unit);
    let mut deadlines = Deadlines::<Occupancy, 2>::new();
    let registration = deadlines.arm(first, 100).unwrap();
    state
        .request_leave(first, LeaveDestination::wait(registration))
        .unwrap();
    assert_eq!(state.pure_wait(unit), Ok((first, registration)));
    assert_eq!(state.settle_timeout(first, registration), Err(Error::Busy));
    state.commit_leave(first).unwrap();
    state.settle_timeout(first, registration).unwrap();
    assert_eq!(state.settle_timeout(first, registration), Err(Error::Gone));
    let second = dispatch(&mut state, processor, unit);
    assert_ne!(first, second);

    let wait = Tocks::<_, 1>::new().arm(WaitSetId(1), second).unwrap();
    state.check_observation_arm(second).unwrap();
    state
        .request_leave(second, LeaveDestination::observe(wait))
        .unwrap();
    assert_eq!(state.check_observation_arm(second), Err(Error::Busy));
    assert_eq!(state.observation_wait(unit, admission), Ok((second, wait)));
    state.withdraw_observation(second, wait).unwrap();
    assert_eq!(state.settle_observation(second, wait), Err(Error::Busy));
    state.commit_leave(second).unwrap();
    state.settle_observation(second, wait).unwrap();
    assert!(!state.admitted(unit));

    let admission = state
        .submit(unit, Processors::Any, Class::Ordinary)
        .unwrap();
    let third = dispatch(&mut state, processor, unit);
    let observed = Tocks::<_, 1>::new().arm(WaitSetId(2), third).unwrap();
    state
        .request_leave(third, LeaveDestination::observe(observed))
        .unwrap();
    assert_eq!(state.withdraw_observation(third, wait), Err(Error::Gone));
    assert_eq!(state.settle_observation(third, wait), Err(Error::Gone));
    state.withdraw_observation(third, observed).unwrap();
    assert_eq!(state.settle_observation(third, observed), Err(Error::Busy));
    state.commit_leave(third).unwrap();
    state.settle_observation(third, observed).unwrap();
    assert_eq!(state.admission(unit), None);
    assert_eq!(state.withdraw_unstarted(unit, admission), Err(Error::Gone));

    state
        .submit(unit, Processors::Any, Class::Ordinary)
        .unwrap();
    let fourth = dispatch(&mut state, processor, unit);
    let registration = deadlines.arm(fourth, 200).unwrap();
    state
        .request_leave(fourth, LeaveDestination::wait(registration))
        .unwrap();
    state.release_pure_wait(fourth, registration);
    assert_eq!(state.check_occupied(fourth), Ok(()));
    state.commit_leave(fourth).unwrap();
    assert!(!state.admitted(unit));
}

#[test]
fn ready_order_survives_filtered_dispatch_requeue_and_slot_reuse() {
    let (_units, [head, middle, next, tail]) = room_units::<4>();
    let first = ProcessorId::new(1);
    let peer = ProcessorId::new(2);
    let mut state = state(head);
    state.attach(first).unwrap();
    state.attach(peer).unwrap();
    let original = state
        .submit(head, Processors::Qualified(peer, None), Class::Ordinary)
        .unwrap();
    state
        .submit(middle, Processors::Any, Class::Ordinary)
        .unwrap();
    state
        .submit(next, Processors::Any, Class::Ordinary)
        .unwrap();
    let last = state
        .submit(tail, Processors::Any, Class::Ordinary)
        .unwrap();

    // Filter past the head and move only the compatible middle entry to the tail.
    let occupied = dispatch(&mut state, first, middle);
    state
        .request_leave(occupied, LeaveDestination::READY)
        .unwrap();
    state.commit_leave(occupied).unwrap();
    assert_eq!(state.candidate(first), Ok(Some(next)));
    assert_eq!(state.candidate(peer), Ok(Some(head)));

    // Remove the requeued tail, then reuse both end slots for new admissions.
    state.cancel_ready(middle).unwrap();
    state.withdraw_unstarted(head, original).unwrap();
    state.withdraw_unstarted(tail, last).unwrap();
    state
        .submit(middle, Processors::Any, Class::Ordinary)
        .unwrap();
    state
        .submit(tail, Processors::Any, Class::Ordinary)
        .unwrap();
    for expected in [next, middle, tail] {
        let occupied = dispatch(&mut state, first, expected);
        state
            .request_leave(occupied, LeaveDestination::RELEASE)
            .unwrap();
        state.commit_leave(occupied).unwrap();
    }
    assert_eq!(state.candidate(first), Ok(None));
}

#[test]
fn prepared_dispatch_rejects_replaced_admission_participation_and_occupied_round() {
    let (_units, [unit]) = room_units::<1>();
    let processor = ProcessorId::new(3);
    let mut state = state(unit);
    state.attach(processor).unwrap();
    let original = state
        .submit(unit, Processors::Any, Class::Ordinary)
        .unwrap();
    let candidate = state.nominate(processor).unwrap().unwrap();
    state.withdraw_unstarted(unit, original).unwrap();
    let replacement = state
        .submit(unit, Processors::Any, Class::Ordinary)
        .unwrap();
    assert_ne!(original, replacement);
    assert_eq!(state.check_candidate_ready(candidate), Err(Error::Busy));
    assert_eq!(state.occupy_candidate(candidate, false), Err(Error::Busy));

    let candidate = state.nominate(processor).unwrap().unwrap();
    let round = state.participation(processor).unwrap();
    assert_eq!(state.begin_detach(round), Ok(None));
    state.check_detach(round, processor).unwrap();
    state.commit_detach(round);
    assert_eq!(state.check_candidate_ready(candidate), Err(Error::Busy));
    state.attach(processor).unwrap();
    assert_eq!(state.check_candidate_ready(candidate), Err(Error::Busy));
    assert_eq!(state.occupy_candidate(candidate, false), Err(Error::Busy));

    let candidate = state.nominate(processor).unwrap().unwrap();
    assert_eq!(state.check_candidate_ready(candidate), Ok(()));
    let peer = ProcessorId::new(4);
    state.attach(peer).unwrap();
    let occupied = dispatch(&mut state, peer, unit);
    assert_eq!(state.check_candidate_ready(candidate), Err(Error::Busy));
    state
        .request_leave(occupied, LeaveDestination::READY)
        .unwrap();
    state.commit_leave(occupied).unwrap();
    assert_eq!(state.occupy_candidate(candidate, false), Err(Error::Busy));
    let current = dispatch(&mut state, processor, unit);
    assert_eq!(current.admission(), replacement);
    assert_ne!(current, occupied);
}

#[test]
fn fault_rearm_requires_the_immediate_ready_successor() {
    let (_, [unit]) = room_units::<1>();
    let mut state = state(unit);
    let processor = ProcessorId::new(1);
    state.attach(processor).unwrap();
    state
        .submit(unit, Processors::Any, Class::Ordinary)
        .unwrap();
    let first = dispatch(&mut state, processor, unit);
    let mut deadlines = Deadlines::<Occupancy, 1>::new();
    let pending = deadlines.reserve(first, 100).unwrap();
    state
        .request_leave(first, LeaveDestination::wait(pending.id()))
        .unwrap();
    let original = pending.commit();
    assert!(!state.ready_after(first));
    assert_eq!(state.check_ready_after(first), Err(Error::Busy));
    assert_eq!(state.rearm_after(first, original), Err(Error::Gone));
    state.commit_leave(first).unwrap();
    state.settle_timeout(first, original).unwrap();
    assert!(state.ready_after(first));

    deadlines.withdraw(original, first).unwrap();
    let pending = deadlines.reserve(first, 200).unwrap();
    state.rearm_after(first, pending.id()).unwrap();
    let fresh = pending.commit();
    assert_ne!(original, fresh);
    assert_eq!(state.candidate(processor), Ok(None));
    assert_eq!(state.settle_timeout(first, original), Err(Error::Gone));
    state.settle_timeout(first, fresh).unwrap();
    deadlines.withdraw(fresh, first).unwrap();
    let second = dispatch(&mut state, processor, unit);
    state
        .request_leave(second, LeaveDestination::READY)
        .unwrap();
    state.commit_leave(second).unwrap();
    assert!(!state.ready_after(first));
    assert_eq!(state.check_ready_after(first), Err(Error::Gone));
    assert_eq!(state.rearm_after(first, original), Err(Error::Gone));
    let refused = {
        let pending = deadlines.reserve(first, 300).unwrap();
        assert_eq!(state.rearm_after(first, pending.id()), Err(Error::Gone));
        pending.id()
    };
    assert!(state.ready_after(second));
    assert_eq!(deadlines.earliest(), None);
    let pending = deadlines.reserve(second, 400).unwrap();
    assert_ne!(pending.id(), refused);
    state.rearm_after(second, pending.id()).unwrap();
    let current = pending.commit();
    assert_eq!(state.pure_wait(unit), Ok((second, current)));
    assert_eq!(deadlines.earliest(), Some(400));
}

#[test]
fn closing_admission_retains_occupied_until_its_original_leave() {
    let (_, [unit]) = room_units::<1>();
    let processor = ProcessorId::new(1);
    let peer = ProcessorId::new(2);
    let mut state = state(unit);
    state.attach(processor).unwrap();
    state.attach(peer).unwrap();
    state
        .submit(unit, Processors::Any, Class::Ordinary)
        .unwrap();
    let original = dispatch(&mut state, processor, unit);
    assert_eq!(state.check_continuing(original), Ok(()));
    state.begin_stop(unit, true).unwrap();
    assert_eq!(state.check_occupied(original), Ok(()));
    assert_eq!(state.check_continuing(original), Err(Error::Busy));
    assert_eq!(state.candidate(peer), Ok(None));
    assert_eq!(
        state.submit(unit, Processors::Any, Class::Ordinary),
        Err(Error::Busy)
    );
    assert_eq!(
        state.request_leave(original, LeaveDestination::READY),
        Err(Error::Busy)
    );
    state
        .request_leave(original, LeaveDestination::RELEASE)
        .unwrap();
    state.commit_leave(original).unwrap();
    assert_eq!(state.check_occupied(original), Err(Error::Gone));
    assert_eq!(state.check_continuing(original), Err(Error::Gone));
    assert!(!state.admitted(unit));
    let replacement = state
        .submit(unit, Processors::Any, Class::Ordinary)
        .unwrap();
    assert_ne!(replacement, original.admission());
    assert_eq!(state.commit_leave(original), Err(Error::Gone));
    assert_eq!(state.candidate(peer), Ok(Some(unit)));
}

#[test]
fn withdrawn_preparation_spends_identity_but_not_first_entry() {
    let (_units, [unit]) = room_units::<1>();
    let processor = ProcessorId::new(1);
    let mut state = state(unit);
    state.attach(processor).unwrap();
    let admission = state
        .submit(unit, Processors::Any, Class::Ordinary)
        .unwrap();
    let first = state.nominate(processor).unwrap().unwrap();
    let prepared = state.prepare_occupancy(first).unwrap();
    assert_eq!(state.check_occupied(prepared), Ok(()));
    assert_eq!(state.ready_started(unit, admission), Err(Error::Busy));
    state.withdraw_prepared(prepared).unwrap();
    assert_eq!(state.check_occupied(prepared), Err(Error::Gone));
    assert_eq!(state.ready_started(unit, admission), Ok(false));
    assert_eq!(state.prepare_occupancy(first), Err(Error::Busy));

    let next = state.nominate(processor).unwrap().unwrap();
    let next = state.prepare_occupancy(next).unwrap();
    assert_eq!(next.admission(), prepared.admission());
    assert_eq!(next.processor(), prepared.processor());
    assert_ne!(next.id, prepared.id);
    assert_eq!(state.arm_prepared(prepared), Err(Error::Gone));
    assert_eq!(state.withdraw_prepared(prepared), Err(Error::Gone));
    let participant = state.participation(processor).unwrap();
    assert_eq!(state.begin_detach(participant), Ok(Some(next)));
    assert_eq!(state.arm_prepared(next), Err(Error::Busy));
    state.withdraw_prepared(next).unwrap();
    assert_eq!(state.begin_detach(participant), Ok(None));
    assert_eq!(state.ready_started(unit, admission), Ok(false));
    state.withdraw_unstarted(unit, admission).unwrap();
}

#[test]
fn withdrawal_preserves_a_saved_continuation_and_releases_a_closed_admission() {
    let (_units, [unit]) = room_units::<1>();
    let processor = ProcessorId::new(1);
    let mut state = state(unit);
    state.attach(processor).unwrap();
    let admission = state
        .submit(unit, Processors::Any, Class::Ordinary)
        .unwrap();
    let candidate = state.nominate(processor).unwrap().unwrap();
    let first = state.prepare_occupancy(candidate).unwrap();
    state.arm_prepared(first).unwrap();
    state.request_leave(first, LeaveDestination::READY).unwrap();
    state.commit_leave(first).unwrap();

    let candidate = state.nominate(processor).unwrap().unwrap();
    let again = state.prepare_occupancy(candidate).unwrap();
    state.withdraw_prepared(again).unwrap();
    assert_eq!(state.withdraw_unstarted(unit, admission), Err(Error::Busy));
    assert_eq!(state.ready_started(unit, admission), Ok(true));

    let candidate = state.nominate(processor).unwrap().unwrap();
    let closing = state.prepare_occupancy(candidate).unwrap();
    state.begin_stop(unit, true).unwrap();
    assert_eq!(state.arm_prepared(closing), Err(Error::Busy));
    state.withdraw_prepared(closing).unwrap();
    assert!(!state.admitted(unit));
    assert_eq!(state.nominate(processor), Ok(None));
}

#[test]
fn a_call_can_arm_before_departure_but_only_its_own_wait_can_settle() {
    let (_units, [unit]) = room_units::<1>();
    let processor = ProcessorId::new(1);
    let mut state = state(unit);
    state.attach(processor).unwrap();
    state
        .submit(unit, Processors::Any, Class::Ordinary)
        .unwrap();
    let original = dispatch(&mut state, processor, unit);
    state
        .accept_leave(PreparedLeave::call(TEST_SEAL, original, |_| ()))
        .unwrap();
    assert_eq!(state.check_call_arm(original), Ok(()));
    assert_eq!(state.call_departed(original), Err(Error::Busy));
    assert_eq!(state.settle_call(original), Err(Error::Busy));
    assert_eq!(state.withdraw_call(original), Err(Error::Busy));
    state.commit_leave(original).unwrap();
    assert_eq!(state.call_departed(original), Ok(()));
    state.settle_call(original).unwrap();
    assert_eq!(state.settle_call(original), Err(Error::Gone));

    let next = dispatch(&mut state, processor, unit);
    assert_ne!(next, original);
    state
        .accept_leave(PreparedLeave::call(TEST_SEAL, next, |_| ()))
        .unwrap();
    state.commit_leave(next).unwrap();
    assert_eq!(state.withdraw_call(original), Err(Error::Gone));
    assert_eq!(state.call_departed(next), Ok(()));
    state.withdraw_call(next).unwrap();
    assert_eq!(state.withdraw_call(next), Err(Error::Gone));
    assert_eq!(state.settle_call(next), Err(Error::Gone));
    assert!(!state.admitted(unit));
    assert!(state.nominate(processor).unwrap().is_none());
}

#[test]
fn only_the_original_major_can_open_participation_once() {
    let (_units, [kernel, user]) = room_units::<2>();
    let major = ProcessorId::new(19);
    let peer = ProcessorId::new(291);
    let mut room = state(kernel);
    room.boot = Some(BootGate::Pending(major));
    let admission = room
        .submit(kernel, Processors::Qualified(major, None), Class::Ordinary)
        .unwrap();
    assert_eq!(
        room.check_first_admission((kernel, admission), user),
        Ok(())
    );
    assert_eq!(room.attach(peer), Err(Error::State));
    assert_eq!(room.seal(peer), Err(Error::State));
    assert_eq!(room.attach(major), Err(Error::State));
    room.seal(major).unwrap();
    assert_eq!(room.seal(major), Err(Error::Gone));
    room.attach(peer).unwrap();
    room.attach(major).unwrap();
    assert_eq!(room.candidate(peer), Ok(None));
    assert_eq!(room.candidate(major), Ok(Some(kernel)));
}

#[test]
fn sealed_park_keeps_original_and_consumes_once() {
    use core::cell::Cell;
    for exit in [false, true] {
        let (_units, [unit]) = room_units::<1>();
        let processor = ProcessorId::new(1);
        let mut room = state(unit);
        room.attach(processor).unwrap();
        room.submit(unit, Processors::Any, Class::Ordinary).unwrap();
        let original = dispatch(&mut room, processor, unit);
        let writes = Cell::new(0);
        let input = || {
            let apply = |id: Occupancy| {
                assert_eq!(id, original);
                writes.set(writes.get() + 1);
                73
            };
            if exit {
                PreparedLeave::exit(TEST_SEAL, original, apply)
            } else {
                PreparedLeave::call(TEST_SEAL, original, apply)
            }
        };
        let _ = input();
        room.check_continuing(original).unwrap();
        assert_eq!(writes.get(), 0);
        assert_eq!(room.accept_leave(input()), Ok(73));
        assert_eq!(writes.get(), 1);
        assert_eq!(room.accept_leave(input()), Err(Error::Busy));
        assert_eq!(writes.get(), 1);
        if exit {
            assert_eq!(room.end_parked(original), Ok(true));
        } else {
            assert_eq!(room.check_call_arm(original), Ok(()));
        }
    }
}

#[test]
fn call_checks_original_before_successor_and_exit_needs_no_successor() {
    use core::cell::Cell;
    let (_units, [unit]) = room_units::<1>();
    let processor = ProcessorId::new(1);
    let mut room = state(unit);
    room.attach(processor).unwrap();
    room.submit(unit, Processors::Any, Class::Ordinary).unwrap();
    let slot = room.unit_slot(unit).unwrap();
    let Placement::Ready(ready) = &mut room.admissions.get_mut(slot).placement else {
        panic!()
    };
    ready.id = OccupancyId(NonZeroU64::MAX);
    let original = dispatch(&mut room, processor, unit);
    let writes = Cell::new(0);
    let apply = |_: Occupancy| writes.set(writes.get() + 1);
    let mut stale = original;
    stale.processor = ProcessorId::new(9);
    assert_eq!(
        room.accept_leave(PreparedLeave::call(TEST_SEAL, stale, apply)),
        Err(Error::Gone)
    );
    assert_eq!(
        room.accept_leave(PreparedLeave::call(TEST_SEAL, original, apply)),
        Err(Error::IdentityExhausted)
    );
    room.check_continuing(original).unwrap();
    assert_eq!(writes.get(), 0);
    assert_eq!(
        room.accept_leave(PreparedLeave::exit(TEST_SEAL, original, apply)),
        Ok(())
    );
    assert_eq!(
        room.accept_leave(PreparedLeave::call(TEST_SEAL, original, apply)),
        Err(Error::Busy)
    );
    assert_eq!(room.commit_leave(original), Err(Error::Busy));
    assert_eq!(room.end_parked(original), Ok(true));
    assert_eq!(writes.get(), 1);
}
