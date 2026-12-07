//! Check the shared Room state, not a fabricated machine departure receipt.

use super::*;
use crate::basis::{
    sign::{Deadlines, Tocks, WaitSetId},
    unit::{UnitId, room_units},
};
use crate::metal::processor::treaty::ProcessorId;
use core::num::NonZeroU64;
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
        .request_leave(resumed, LeaveDestination::Ready)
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
        state.occupy_candidate(candidate, true),
        Err(Error::IdentityExhausted)
    );
    assert_eq!(state.nominate(processor).unwrap(), Some(candidate));
    let occupancy = state.occupy_candidate(candidate, false).unwrap();
    state
        .request_leave(occupancy, LeaveDestination::Release)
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
        .request_leave(first, LeaveDestination::Wait(registration))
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
        .submit(unit, Processors::Any, Class::Ordinary)
        .unwrap();
    let third = dispatch(&mut state, processor, unit);
    let observed = Tocks::<_, 1>::new().arm(WaitSetId(2), third).unwrap();
    state
        .request_leave(third, LeaveDestination::Observe(observed))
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
        .request_leave(fourth, LeaveDestination::Wait(registration))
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
        .request_leave(occupied, LeaveDestination::Ready)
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
            .request_leave(occupied, LeaveDestination::Release)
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
        .request_leave(occupied, LeaveDestination::Ready)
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
    let mut deadlines = Deadlines::<Occupancy, 2>::new();
    let original = deadlines.arm(first, 100).unwrap();
    state
        .request_leave(first, LeaveDestination::Wait(original))
        .unwrap();
    assert!(!state.ready_after(first));
    state.commit_leave(first).unwrap();
    state.settle_timeout(first, original).unwrap();
    assert!(state.ready_after(first));

    let fresh = deadlines.arm(first, 200).unwrap();
    state.rearm_after(first, fresh).unwrap();
    assert_eq!(state.candidate(processor), Ok(None));
    assert_eq!(state.settle_timeout(first, original), Err(Error::Gone));
    state.settle_timeout(first, fresh).unwrap();
    let second = dispatch(&mut state, processor, unit);
    state
        .request_leave(second, LeaveDestination::Ready)
        .unwrap();
    state.commit_leave(second).unwrap();
    assert!(!state.ready_after(first));
    assert_eq!(state.rearm_after(first, original), Err(Error::Gone));
    assert!(state.ready_after(second));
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
    state.begin_stop(unit, true).unwrap();
    assert_eq!(state.check_occupied(original), Ok(()));
    assert_eq!(state.candidate(peer), Ok(None));
    assert_eq!(
        state.submit(unit, Processors::Any, Class::Ordinary),
        Err(Error::Busy)
    );
    assert_eq!(
        state.request_leave(original, LeaveDestination::Ready),
        Err(Error::Busy)
    );
    state
        .request_leave(original, LeaveDestination::Release)
        .unwrap();
    state.commit_leave(original).unwrap();
    assert_eq!(state.check_occupied(original), Err(Error::Gone));
    assert!(!state.admitted(unit));
    let replacement = state
        .submit(unit, Processors::Any, Class::Ordinary)
        .unwrap();
    assert_ne!(replacement, original.admission());
    assert_eq!(state.commit_leave(original), Err(Error::Gone));
    assert_eq!(state.candidate(peer), Ok(Some(unit)));
}

#[test]
fn unit_index_and_free_chain_preserve_exact_identity_and_fifo() {
    let (_units, [u0, u1, u2, u3, u4, u5, u6, overflow]) = room_units::<8>();
    let processor = ProcessorId::new(11);
    let mut state = RoomState::new(
        u0.scope(),
        Box::leak(Box::new(Admissions::<7>::new())),
        Box::leak(Box::new(Participants::<1>::new())),
    );
    state.attach(processor).unwrap();

    assert!(!Admissions::<0>::new().accepts());
    assert!(!Participants::<0>::new().accepts());
    let (_foreign_pool, [foreign]) = room_units::<1>();
    assert_ne!(foreign.scope(), u0.scope());
    assert_eq!(
        state.submit(foreign, Processors::Any, Class::Ordinary),
        Err(Error::Gone)
    );
    assert!(state.admissions.tree.is_empty());
    let initial = [u3, u1, u5, u0, u6, u2, u4];
    for unit in initial {
        state
            .submit(unit, Processors::Any, Class::Ordinary)
            .unwrap();
    }
    assert_eq!(state.admissions.tree.len(), 7);
    assert_eq!(
        state.submit(overflow, Processors::Any, Class::Ordinary),
        Err(Error::Capacity)
    );
    assert_eq!(
        state.submit(u3, Processors::Any, Class::Ordinary),
        Err(Error::Busy)
    );

    // The insertion order produces a root with two children. Removing it
    // exercises successor transplant through the same production index.
    let root = state.admissions.tree.root().unwrap();
    let link = state.admissions.tree.link(root);
    assert!(link.left.is_some() && link.right.is_some());
    let root_unit = state.admissions.get(root).unit;
    assert_eq!(root_unit, u3);

    let stale = state.nominate(processor).unwrap().unwrap();
    let removed =
        [u3, u0, u5, u1].map(|unit| (unit, state.admission(unit).expect("original admission")));
    for (unit, original) in removed {
        state.withdraw_unstarted(unit, original).unwrap();
        assert!(!state.admitted(unit));
    }
    assert_eq!(state.admissions.tree.len(), 3);
    assert_eq!(state.check_candidate_ready(stale), Err(Error::Busy));

    for (unit, original) in removed {
        let replacement = state
            .submit(unit, Processors::Any, Class::Ordinary)
            .unwrap();
        assert_ne!(replacement, original);
    }

    // Count actual comparisons along the production tree's ordered search.
    let mut maximum = 0;
    for unit in [u6, u2, u4, u3, u0, u5, u1] {
        let mut checks = 0;
        let found = state.admissions.tree.find(|slot| {
            checks += 1;
            unit.index_key()
                .cmp(&state.admissions.get(slot).unit.index_key())
        });
        assert!(found.is_some());
        maximum = maximum.max(checks);
    }
    assert!(
        maximum <= 6,
        "7-node red-black lookup used {maximum} comparisons"
    );

    for expected in [u6, u2, u4, u3, u0, u5, u1] {
        let occupied = dispatch(&mut state, processor, expected);
        state
            .request_leave(occupied, LeaveDestination::Release)
            .unwrap();
        state.commit_leave(occupied).unwrap();
    }
    assert_eq!(state.admissions.tree.len(), 0);
    assert!(state.admissions.tree.is_empty());
    assert_eq!(state.candidate(processor), Ok(None));

    let final_admission = state
        .submit(overflow, Processors::Any, Class::Ordinary)
        .unwrap();
    assert!(state.admitted(overflow));
    state.withdraw_unstarted(overflow, final_admission).unwrap();
    assert!(state.admissions.tree.is_empty());
}

#[test]
fn processor_index_reuses_slots_without_reusing_participation_rounds() {
    let (_units, [unit]) = room_units::<1>();
    let processors = [
        ProcessorId::new(17),
        ProcessorId::new(3),
        ProcessorId::new(29),
        ProcessorId::new(11),
    ];
    let mut state = RoomState::new(
        unit.scope(),
        Box::leak(Box::new(Admissions::<1>::new())),
        Box::leak(Box::new(Participants::<4>::new())),
    );
    for processor in processors {
        state.attach(processor).unwrap();
    }
    let original: [ParticipationId; 4] = core::array::from_fn(|i| {
        state
            .participation(processors[i])
            .expect("indexed participant")
    });
    assert_eq!(state.participants.tree.len(), 4);
    let root = state.participants.tree.root().unwrap();
    let link = state.participants.tree.link(root);
    assert!(link.left.is_some() && link.right.is_some());
    let root_processor = state.participants.get(root).processor;
    assert!(processors.contains(&root_processor));
    assert_eq!(state.attach(ProcessorId::new(41)), Err(Error::Capacity));

    for processor in [
        root_processor,
        processors[2],
        processors[0],
        processors[3],
        processors[1],
    ] {
        let Some(id) = state.participation(processor) else {
            continue;
        };
        assert_eq!(state.begin_detach(id), Ok(None));
        state.check_detach(id, processor).unwrap();
        state.commit_detach(id);
        assert_eq!(state.participation(processor), None);
    }
    assert!(state.participants.tree.is_empty());

    for processor in [processors[1], processors[3], processors[0], processors[2]] {
        state.attach(processor).unwrap();
        let replacement = state.participation(processor).unwrap();
        let previous = original[processors.iter().position(|p| *p == processor).unwrap()];
        assert_ne!(replacement, previous);
        assert_eq!(state.check_detach(previous, processor), Err(Error::Gone));
    }
    assert_eq!(state.participants.tree.len(), 4);

    let mut maximum = 0;
    for processor in processors {
        let mut checks = 0;
        let found = state.participants.tree.find(|slot| {
            checks += 1;
            processor
                .get()
                .cmp(&state.participants.get(slot).processor.get())
        });
        assert_eq!(found, state.participation(processor).map(|id| id.slot));
        maximum = maximum.max(checks);
    }
    assert!(
        maximum <= 5,
        "4-node ProcessorId lookup used {maximum} comparisons"
    );
}
