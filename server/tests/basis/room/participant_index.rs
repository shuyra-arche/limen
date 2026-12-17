//! Participant index and identity-exhaustion contracts.

use super::*;
use crate::basis::{room::Admissions, unit::room_units};
use std::boxed::Box;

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
    assert_eq!(state.participants.entries.records().len(), 4);
    let root = state.participants.entries.tree().root().unwrap();
    let link = state.participants.entries.tree().link(root);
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
    assert!(state.participants.entries.tree().is_empty());

    for processor in [processors[1], processors[3], processors[0], processors[2]] {
        state.attach(processor).unwrap();
        let replacement = state.participation(processor).unwrap();
        let previous = original[processors.iter().position(|p| *p == processor).unwrap()];
        assert_ne!(replacement, previous);
        assert_eq!(state.check_detach(previous, processor), Err(Error::Gone));
    }
    assert_eq!(state.participants.entries.records().len(), 4);

    let mut maximum = 0;
    for processor in processors {
        let mut checks = 0;
        let found = state.participants.entries.tree().find(|slot| {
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

#[test]
fn final_participation_round_can_detach_without_reusing_identity() {
    let (_units, [unit]) = room_units::<1>();
    let processor = ProcessorId::new(1);
    let peer = ProcessorId::new(2);
    let mut state = RoomState::new(
        unit.scope(),
        Box::leak(Box::new(Admissions::<1>::new())),
        Box::leak(Box::new(Participants::<2>::new())),
    );
    state.participants.next_round = Some(NonZeroU64::MAX);
    state.attach(processor).unwrap();
    let original = state.participation(processor).unwrap();
    assert_eq!(original.round, NonZeroU64::MAX);
    let free = state.participants.entries.records().vacant();
    assert_eq!(state.attach(processor), Err(Error::Busy));
    assert_eq!(state.attach(peer), Err(Error::IdentityExhausted));
    assert_eq!(state.participants.entries.records().vacant(), free);
    assert_eq!(state.participants.entries.records().len(), 1);

    assert_eq!(state.begin_detach(original), Ok(None));
    state.check_detach(original, processor).unwrap();
    state.commit_detach(original);
    assert!(state.participants.entries.tree().is_empty());
    assert_eq!(state.check_detach(original, processor), Err(Error::Gone));
    assert_eq!(state.attach(processor), Err(Error::IdentityExhausted));
    assert_eq!(state.participation(processor), None);
}
