use super::{BindingPosition, Generation};
use crate::{
    basis::cage::CageStorage,
    metal::sync::treaty::{TurnMode, TurnWorkspace},
};
use core::num::NonZeroU64;
use std::boxed::Box;

#[test]
fn binding_reuse_rejects_the_previous_generation() {
    crate::metal::processor::executor::local::supply::<1>();
    let storage = Box::leak(Box::new(CageStorage::new()));
    let owner = storage.create().unwrap();
    let cage = owner.reference();
    let mut work = TurnWorkspace::<1>::new();
    let mut plan = work.plan();
    cage.plan(&mut plan);
    plan.acquire(TurnMode::Slow, |held| {
        let first = cage.bind(held).unwrap();
        let previous = first.proof();
        first.release(held);
        let second = cage.bind(held).unwrap();
        assert_eq!(previous.slot, second.proof().slot);
        assert_ne!(previous.generation, second.proof().generation);
        let state = cage.locked(held).unwrap();
        assert!(!state.has_binding(previous));
        assert!(state.has_binding(second.proof()));
        second.release(held);
        assert_eq!(cage.locked(held).unwrap().positions.bindings, 0);
    })
    .unwrap();
}

#[test]
fn last_binding_generation_settles_without_reusing_its_slot() {
    crate::metal::processor::executor::local::supply::<1>();
    let storage = Box::leak(Box::new(CageStorage::new()));
    let owner = storage.create().unwrap();
    let cage = owner.reference();
    let mut work = TurnWorkspace::<1>::new();
    let mut plan = work.plan();
    cage.plan(&mut plan);
    plan.acquire(TurnMode::Slow, |held| {
        let previous =
            Generation::try_from(NonZeroU64::new(u64::from(u32::MAX) - 1).unwrap()).unwrap();
        cage.locked(held).unwrap().positions.resident.binding_slots[0] =
            BindingPosition::Vacant(Some(previous));
        let last = cage.bind(held).unwrap();
        let proof = last.proof();
        assert_eq!(proof.slot, 0);
        assert_eq!(proof.generation, Generation::LAST);
        last.release(held);
        let state = cage.locked(held).unwrap();
        assert!(matches!(
            state.positions.resident.binding_slots[0],
            BindingPosition::Retired
        ));
        assert!(!state.has_binding(proof));
        let next = cage.bind(held).unwrap();
        assert_eq!(next.proof().slot, 1);
        next.release(held);
        assert_eq!(cage.locked(held).unwrap().positions.bindings, 0);
    })
    .unwrap();
}
