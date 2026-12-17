//! Admission index and identity-exhaustion contracts.

use super::*;
use crate::basis::{
    room::{Class, LeaveDestination, Participants, Processors},
    unit::room_units,
};
use metal::processor::treaty::ProcessorId;
use std::boxed::Box;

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
    assert!(state.admissions.entries.tree().is_empty());
    let initial = [u3, u1, u5, u0, u6, u2, u4];
    for unit in initial {
        state
            .submit(unit, Processors::Any, Class::Ordinary)
            .unwrap();
    }
    assert_eq!(state.admissions.entries.records().len(), 7);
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
    let root = state.admissions.entries.tree().root().unwrap();
    let link = state.admissions.entries.tree().link(root);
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
    assert_eq!(state.admissions.entries.records().len(), 3);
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
        let found = state.admissions.entries.tree().find(|slot| {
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
        let candidate = state.nominate(processor).unwrap().unwrap();
        assert_eq!(candidate.unit(), expected);
        let occupied = state.occupy_candidate(candidate, false).unwrap();
        state
            .request_leave(occupied, LeaveDestination::RELEASE)
            .unwrap();
        state.commit_leave(occupied).unwrap();
    }
    assert_eq!(state.admissions.entries.records().len(), 0);
    assert!(state.admissions.entries.tree().is_empty());
    assert_eq!(state.candidate(processor), Ok(None));

    let final_admission = state
        .submit(overflow, Processors::Any, Class::Ordinary)
        .unwrap();
    assert!(state.admitted(overflow));
    state.withdraw_unstarted(overflow, final_admission).unwrap();
    assert!(state.admissions.entries.tree().is_empty());
}

#[test]
fn final_admission_ordinal_does_not_block_original_settlement() {
    let (_units, [unit, other]) = room_units::<2>();
    let processor = ProcessorId::new(1);
    let mut state = RoomState::new(
        unit.scope(),
        Box::leak(Box::new(Admissions::<2>::new())),
        Box::leak(Box::new(Participants::<1>::new())),
    );
    state.attach(processor).unwrap();
    state.admissions.next = Some(AdmissionId(NonZeroU64::MAX));
    let admission = state
        .submit(unit, Processors::Any, Class::Ordinary)
        .unwrap();
    assert_eq!(admission, AdmissionId(NonZeroU64::MAX));
    let free = state.admissions.entries.records().vacant();
    assert_eq!(
        state.submit(unit, Processors::Any, Class::Ordinary),
        Err(Error::Busy)
    );
    assert_eq!(
        state.submit(other, Processors::Any, Class::Ordinary),
        Err(Error::IdentityExhausted)
    );
    assert_eq!(state.admissions.entries.records().vacant(), free);
    assert_eq!(state.admissions.entries.records().len(), 1);

    let candidate = state.nominate(processor).unwrap().unwrap();
    let original = state.occupy_candidate(candidate, false).unwrap();
    state
        .request_leave(original, LeaveDestination::RELEASE)
        .unwrap();
    state.commit_leave(original).unwrap();
    assert!(state.admissions.entries.tree().is_empty());
    assert_eq!(state.commit_leave(original), Err(Error::Gone));
    assert_eq!(
        state.submit(unit, Processors::Any, Class::Ordinary),
        Err(Error::IdentityExhausted)
    );
    assert_eq!(state.candidate(processor), Ok(None));
}

#[test]
fn duplicate_then_fund_then_supply_errors_leave_the_original_ready() {
    let (_units, [unit, other]) = room_units::<2>();
    let processor = ProcessorId::new(1);
    let mut state = RoomState::new(
        unit.scope(),
        Box::leak(Box::new(Admissions::<1>::new())),
        Box::leak(Box::new(Participants::<1>::new())),
    );
    let absent = crate::basis::room::FundId {
        room: unit.scope(),
        participant: state.attachment_position(processor).unwrap(),
    };
    state.attach(processor).unwrap();
    state.admissions.next = Some(AdmissionId(NonZeroU64::MAX));
    let original = state
        .submit(unit, Processors::Any, Class::Ordinary)
        .unwrap();

    // The ordinary participant has no Fund. Both slot and ordinal are exhausted.
    assert_eq!(
        state.submit(unit, Processors::Any, Class::Funded(absent)),
        Err(Error::Busy)
    );
    assert_eq!(
        state.submit(other, Processors::Any, Class::Funded(absent)),
        Err(Error::Gone)
    );
    assert_eq!(
        state.submit(other, Processors::Any, Class::Ordinary),
        Err(Error::Capacity)
    );
    assert_eq!(state.nominate(processor).unwrap().unwrap().unit(), unit);
    state.withdraw_unstarted(unit, original).unwrap();
    assert_eq!(
        state.submit(other, Processors::Any, Class::Ordinary),
        Err(Error::IdentityExhausted)
    );
    assert!(state.admissions.entries.tree().is_empty());
}
