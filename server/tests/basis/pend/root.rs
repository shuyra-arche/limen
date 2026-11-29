use super::*;
use std::boxed::Box;

fn place() -> &'static RootSlot<u8> {
    Box::leak(Box::new(RootSlot::new()))
}

fn issue(place: &'static RootSlot<u8>) -> Result<(RootHolding<u8>, RootRevoker<u8>), Error> {
    let mut workspace = TurnWorkspace::<1>::new();
    let mut plan = workspace.plan();
    place.plan(&mut plan);
    plan.acquire(TurnMode::Fast, |held| place.publish(held, 7))?
}

fn change<T>(
    source: RootHolding<u8>,
    target: &'static RootSlot<u8>,
    commit: impl FnOnce(&mut TurnAccess<'_>) -> Result<T, Error>,
) -> Result<T, Error> {
    let mut workspace = TurnWorkspace::<{ MAX_DEPTH + 2 }>::new();
    let mut plan = workspace.plan();
    source.plan(&mut plan);
    target.plan(&mut plan);
    plan.acquire(TurnMode::Fast, commit)?
}

#[test]
fn physical_receivers_share_and_move_the_original_ledger() {
    let original = place();
    let destination = place();
    let (first, revoker) = issue(original).unwrap();
    let borrow = first.borrow(TurnMode::Slow).unwrap();

    assert!(matches!(
        change(first, original, |held| first.deliver(held, original, false)),
        Err(Error::Installed),
    ));
    let second = change(first, destination, |held| {
        first.deliver(held, destination, false)
    })
    .unwrap();
    assert_eq!(first.pend_id(), second.pend_id());
    assert_eq!(borrow.observe().unwrap().holdings, 2);
    first.release().unwrap();
    assert_eq!(first.release(), Err(Error::Exhausted));
    assert!(matches!(issue(original), Err(Error::Installed)));

    let moved = change(second, original, |held| {
        second.deliver(held, original, true)
    })
    .unwrap();
    assert_eq!(moved.pend_id(), second.pend_id());
    assert_eq!(borrow.observe().unwrap().holdings, 1);
    assert_eq!(second.release(), Err(Error::Exhausted));
    revoker.revoke().unwrap();
    assert_eq!(
        change(moved, destination, |held| moved.resolve(held)),
        Err(Error::Revoked)
    );
    moved.release().unwrap();
    assert_eq!(
        borrow.observe(),
        Ok(RootObservation {
            holdings: 0,
            revoked: true
        })
    );
    assert_eq!(original.reclaim(TurnMode::Slow), Err(Error::References));
    assert!(borrow.release().is_ok());
    original.reclaim(TurnMode::Slow).unwrap();
    let (next, _) = issue(original).unwrap();
    assert_ne!(next.pend_id(), moved.pend_id());
    assert_eq!(revoker.revoke(), Err(Error::Receiver));
    assert_eq!(moved.release(), Err(Error::Receiver));
    next.release().unwrap();
}

#[test]
fn derived_branch_reclaims_its_index_entry_and_keeps_other_roots_independent() {
    let storage = place();
    let (parent, revoke) = issue(storage).unwrap();
    let children: [_; CHILDREN] = core::array::from_fn(|_| {
        let slot = place();
        let (holding, _) = change(parent, slot, |held| parent.derive(held, slot, 3)).unwrap();
        (slot, holding)
    });
    let extra = place();
    assert!(matches!(
        change(parent, extra, |held| parent.derive(held, extra, 1)),
        Err(Error::Capacity)
    ));
    let (removed, held) = children[0];
    held.release().unwrap();
    removed.reclaim(TurnMode::Slow).unwrap();

    let (next, _) = change(parent, extra, |held| parent.derive(held, extra, 1)).unwrap();
    storage
        .0
        .acquire(|slot| {
            let index = &slot.record.children;
            let first = index.after(0).unwrap();
            assert_eq!(first.ordinal, 2);
            assert!(index.contains(2, first.value));
            assert!(!index.contains(1, first.value));
        })
        .unwrap();
    assert_eq!(change(next, extra, |held| next.resolve(held)), Ok(1));
    revoke.revoke().unwrap();
    assert_eq!(
        change(next, extra, |held| next.resolve(held)),
        Err(Error::Revoked)
    );
    assert!(matches!(
        change(parent, removed, |held| parent.derive(held, removed, 1)),
        Err(Error::Revoked)
    ));
    let (independent, _) = issue(removed).unwrap();
    assert_eq!(
        change(independent, removed, |held| independent.resolve(held)),
        Ok(7)
    );
    for (slot, holding) in children.into_iter().skip(1) {
        holding.release().unwrap();
        slot.reclaim(TurnMode::Slow).unwrap();
    }
    next.release().unwrap();
    extra.reclaim(TurnMode::Slow).unwrap();
    parent.release().unwrap();
    storage.reclaim(TurnMode::Slow).unwrap();
    independent.release().unwrap();
}

#[test]
fn busy_receive_keeps_transfer_source_and_retries_exactly_once() {
    use crate::metal::sync::treaty::TurnAcquireError;
    use std::{sync::mpsc, thread};

    let original = place();
    let destination = place();
    let (first, _) = issue(original).unwrap();
    let (entered, waiting) = mpsc::channel();
    let (resume, done) = mpsc::channel();
    let locked = thread::spawn(move || {
        destination
            .0
            .acquire(|_| {
                entered.send(()).unwrap();
                done.recv().unwrap();
            })
            .unwrap();
    });
    waiting.recv().unwrap();
    let busy = change(first, destination, |held| {
        first.deliver(held, destination, true)
    });
    resume.send(()).unwrap();
    locked.join().unwrap();
    assert!(matches!(busy, Err(Error::Acquire(TurnAcquireError::Busy))));
    assert_eq!(
        change(first, destination, |held| first.resolve(held)),
        Ok(7)
    );
    let moved = change(first, destination, |held| {
        first.deliver(held, destination, true)
    })
    .unwrap();
    assert_eq!(moved.pend_id(), first.pend_id());
    assert_eq!(first.release(), Err(Error::Exhausted));
    moved.release().unwrap();
}
