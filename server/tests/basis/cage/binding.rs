use super::Generation;
use crate::{
    basis::cage::CageStorage,
    utils::sync::treaty::{TurnMode, TurnWorkspace},
};
use core::num::NonZeroU64;
use std::boxed::Box;

#[test]
fn binding_reuse_rejects_the_previous_generation() {
    crate::utils::sync::local::supply::<1>();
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
        assert_eq!(
            previous.local().slot().index(),
            second.proof().local().slot().index()
        );
        assert_ne!(
            previous.local().generation(),
            second.proof().local().generation()
        );
        let state = cage.locked(held).unwrap();
        assert!(!state.has_binding(previous));
        assert!(state.has_binding(second.proof()));
        second.release(held);
        assert_eq!(cage.locked(held).unwrap().positions.bindings(), 0);
    })
    .unwrap();
}

#[test]
fn retirement_checks_the_original_receipt_and_returns_only_pending_handles() {
    use crate::basis::cage::{Error, GrantModes};

    crate::utils::sync::local::supply::<1>();
    let storage = Box::leak(Box::new(CageStorage::new()));
    let owner = storage.create().unwrap();
    let independent = owner.reserve().unwrap();
    let cage = owner.reference();
    let mut work = TurnWorkspace::<1>::new();
    let mut plan = work.plan();
    cage.plan(&mut plan);
    plan.acquire(TurnMode::Slow, |held| {
        assert_eq!(
            cage.retire_bound_receive(held, independent),
            Err(Error::WrongAudience)
        );
        let first = cage.bind(held).unwrap();
        let old = cage
            .reserve_bound(held, first.proof(), GrantModes::ALL)
            .unwrap();
        assert_eq!(cage.retire_bound_receive(held, old), Ok(false));
        first.release(held);
        let second = cage.bind(held).unwrap();
        assert_eq!(cage.retire_bound_receive(held, old), Ok(true));
        let fresh = cage
            .reserve_bound(held, second.proof(), GrantModes::ALL)
            .unwrap();
        assert_eq!(fresh.slot(), old.slot());
        assert_ne!(fresh, old);
        assert_eq!(
            cage.retire_bound_receive(held, old),
            Err(Error::StaleReceive)
        );
        assert_eq!(cage.terminal_bound(held, second.proof(), fresh), Ok(None));
        second.release(held);
    })
    .unwrap();
    assert_eq!(cage.advance_receive_retirement(), Ok(true));
    assert_eq!(cage.advance_receive_retirement(), Ok(false));
    owner.receipts().cancel(independent).unwrap();
    owner.receipts().forget(independent).unwrap();
    owner.begin_close().unwrap();
    assert!((0..64).any(|_| owner.advance_close(TurnMode::Slow).unwrap()
        == crate::basis::cage::CloseProgress::Retired));
}

#[test]
fn last_binding_generation_settles_without_reusing_its_slot() {
    crate::utils::sync::local::supply::<1>();
    let storage = Box::leak(Box::new(CageStorage::new()));
    let owner = storage.create().unwrap();
    let cage = owner.reference();
    let mut work = TurnWorkspace::<1>::new();
    let mut plan = work.plan();
    cage.plan(&mut plan);
    plan.acquire(TurnMode::Slow, |held| {
        let previous =
            Generation::try_from(NonZeroU64::new(u64::from(u32::MAX) - 1).unwrap()).unwrap();
        cage.locked(held).unwrap().positions.resident.binding_slots[0] = Some(previous);
        let last = cage.bind(held).unwrap();
        let proof = last.proof();
        assert_eq!(proof.local().slot().index(), 0);
        assert_eq!(proof.local().generation(), Generation::LAST);
        last.release(held);
        let state = cage.locked(held).unwrap();
        let original = &state.positions.resident.binding_slots[0];
        assert_eq!(*original, Some(Generation::LAST));
        assert_eq!(state.positions.bound, 0);
        assert!(!state.has_binding(proof));
        let next = cage.bind(held).unwrap();
        assert_eq!(next.proof().local().slot().index(), 1);
        next.release(held);
        assert_eq!(cage.locked(held).unwrap().positions.bindings(), 0);
    })
    .unwrap();
}

#[test]
fn all_binding_positions_reuse_only_the_original_gap_and_block_segment_return() {
    use super::super::{BINDINGS, CloseProgress, Error, SUPPLIED_BINDINGS};
    use crate::utils::allocator::with_cage_segment_pool;

    const ALL: usize = BINDINGS + SUPPLIED_BINDINGS;
    crate::utils::sync::local::supply::<8>();
    with_cage_segment_pool(|pool| {
        let storage = Box::leak(Box::new(CageStorage::new()));
        let owner = storage.create().unwrap();
        let cage = owner.reference();
        owner.supply(pool, TurnMode::Slow).unwrap();
        let mut work = TurnWorkspace::<1>::new();
        let mut plan = work.plan();
        cage.plan(&mut plan);
        let last = plan
            .acquire(TurnMode::Slow, |held| {
                let mut live: [_; ALL] = core::array::from_fn(|index| {
                    let entry = cage.bind(held).unwrap();
                    assert_eq!(entry.proof().local().slot().index(), index);
                    Some(entry)
                });
                assert_eq!(cage.bind(held).err(), Some(Error::Capacity));
                for gap in (0..ALL).rev() {
                    let removed = live[gap].take().unwrap();
                    let stale = removed.proof();
                    removed.release(held);
                    let state = cage.locked(held).unwrap();
                    assert_eq!(state.positions.bindings(), ALL - 1);
                    assert!(!state.has_binding(stale));
                    assert!(
                        live.iter()
                            .flatten()
                            .all(|entry| state.has_binding(entry.proof()))
                    );
                    let next = cage.bind(held).unwrap();
                    assert_eq!(next.proof().local().slot().index(), gap);
                    let state = cage.locked(held).unwrap();
                    assert_eq!(state.positions.bindings(), ALL);
                    assert!(!state.has_binding(stale));
                    assert!(state.has_binding(next.proof()));
                    live[gap] = Some(next);
                }
                let last = live[ALL - 1].take().unwrap();
                for entry in live.into_iter().flatten() {
                    entry.release(held);
                }
                last
            })
            .unwrap();
        assert_eq!(cage.counts(), Ok((1, 0)));
        owner.begin_close().unwrap();
        for _ in 0..32 {
            assert_eq!(
                owner.advance_close(TurnMode::Slow),
                Ok(CloseProgress::Pending)
            );
        }
        assert_eq!(
            cage.return_segment(pool, TurnMode::Slow),
            Err(Error::References)
        );
        let mut plan = work.plan();
        cage.plan(&mut plan);
        plan.acquire(TurnMode::Slow, |held| last.release(held))
            .unwrap();
        assert_eq!(cage.counts(), Ok((0, 0)));
        assert!(
            (0..32).any(|_| owner.advance_close(TurnMode::Slow).unwrap() == CloseProgress::Retired)
        );
    });
}
