use super::*;
use core::ptr;
use std::boxed::Box;

use crate::{basis::pend::RecordObservation, utils::identity::treaty::Generation};

use crate::{
    basis::pend::{HoldingSlot, RecordCursor, RetirementProgress, StorageBorrow},
    utils::{
        allocator::{fund_pend_pool, treaty::pool::REFERENCE_LIMIT},
        sync::{local, treaty::TurnAcquireError},
    },
};

fn place() -> &'static HoldingSlot<u8> {
    Box::leak(Box::new(HoldingSlot::new()))
}

fn issue(
    pool: &'static PendPool<u8>,
    place: &'static HoldingSlot<u8>,
) -> Result<(HoldingAccess<u8>, BranchRevoker), Error> {
    pool.test_issue(place, 7)
}

fn deliver(
    source: HoldingAccess<u8>,
    held: &mut TurnAccess<'_>,
    receiver: &'static HoldingSlot<u8>,
    mode: DeliveryMode,
) -> Result<HoldingAccess<u8>, Error> {
    let receiver = receiver.prepare(held)?;
    source.deliver_to(held, receiver, mode)
}

fn derive(
    pool: &'static PendPool<u8>,
    receiver: &'static HoldingSlot<u8>,
    held: &mut TurnAccess<'_>,
    source: HoldingAccess<u8>,
    narrowed: u8,
) -> Result<(HoldingAccess<u8>, BranchRevoker), Error> {
    let proof = crate::basis::pend::Derivation::fixture(held, source, narrowed, |_, _| {});
    proof.commit(pool, receiver)
}

fn change<T>(
    pool: &'static PendPool<u8>,
    source: HoldingAccess<u8>,
    target: &'static HoldingSlot<u8>,
    commit: impl FnOnce(&mut TurnAccess<'_>) -> Result<T, Error>,
) -> Result<T, Error> {
    let mut workspace = TurnWorkspace::<{ MAX_DEPTH + 4 }>::new();
    let mut pins = [const { None }; MAX_DEPTH];
    let mut plan = workspace.plan_with_pins(&mut pins);
    source.plan(&mut plan)?;
    target.plan(&mut plan);
    pool.plan_publication(&mut plan);
    plan.acquire(TurnMode::Fast, commit)?
}

fn reclaim(pool: &'static PendPool<u8>, id: PendId, mode: TurnMode) -> Result<(), Error> {
    pool.test_record(id)?.reclaim(mode)
}

#[test]
fn physical_receivers_share_and_move_the_original_ledger() {
    local::supply::<12>();
    let funding = fund_pend_pool::<u8>();
    let pool = funding.supply;
    let original = place();
    let destination = place();
    let (first, revoker) = issue(pool, original).unwrap();
    let moved = first
        .with_borrow(TurnMode::Slow, |borrow| {
            assert!(matches!(
                change(pool, first, original, |held| deliver(
                    first,
                    held,
                    original,
                    DeliveryMode::Share
                )),
                Err(Error::Installed),
            ));
            let second = change(pool, first, destination, |held| {
                deliver(first, held, destination, DeliveryMode::Share)
            })
            .unwrap();
            assert_eq!(first.pend_id(), second.pend_id());
            assert_eq!(borrow.observe().unwrap().holdings, 2);
            assert!(matches!(issue(pool, original), Err(Error::Installed)));
            first.release().unwrap();
            assert_eq!(first.release(), Err(Error::Exhausted));
            let (independent, _) = issue(pool, original).unwrap();
            assert_ne!(independent.pend_id(), first.pend_id());
            independent.release().unwrap();
            reclaim(pool, independent.pend_id(), TurnMode::Slow).unwrap();

            let moved = change(pool, second, original, |held| {
                deliver(second, held, original, DeliveryMode::Transfer)
            })
            .unwrap();
            assert_eq!(moved.pend_id(), second.pend_id());
            assert_eq!(borrow.observe().unwrap().holdings, 1);
            assert_eq!(second.release(), Err(Error::Exhausted));
            revoker.revoke().unwrap();
            assert_eq!(
                change(pool, moved, destination, |held| moved.resolve(held)),
                Err(Error::Revoked)
            );
            moved.release().unwrap();
            assert_eq!(
                borrow.observe(),
                Ok(RecordObservation {
                    holdings: 0,
                    revoked: true
                })
            );
            let branch = first.pend_id();
            assert_eq!(
                std::thread::spawn(move || reclaim(pool, branch, TurnMode::Slow))
                    .join()
                    .unwrap(),
                Err(Error::References),
            );
            moved
        })
        .unwrap();
    let branch = first.pend_id();
    let free = funding.records.capacity().unwrap().free;
    let other = std::thread::spawn(move || reclaim(pool, branch, TurnMode::Slow));
    let local = reclaim(pool, branch, TurnMode::Slow);
    let remote = other.join().unwrap();
    // Discovery and the reserved plan pin can report Busy. Detached
    // return can also await the original pin. Neither refusal establishes
    // that the record has actually been returned.
    let mut reclaimed = 0;
    for result in [local, remote] {
        match result {
            Ok(()) => reclaimed += 1,
            Err(Error::Receiver | Error::Acquire(TurnAcquireError::Busy) | Error::References) => {}
            Err(error) => panic!("unexpected concurrent reclaim refusal: {error:?}"),
        }
    }
    assert!(reclaimed <= 1);
    if reclaimed == 0 {
        reclaim(pool, branch, TurnMode::Slow).unwrap();
    }
    assert_eq!(reclaim(pool, branch, TurnMode::Slow), Err(Error::Receiver));
    assert_eq!(funding.records.capacity().unwrap().free, free + 1);
    let (next, _) = issue(pool, original).unwrap();
    assert_ne!(next.pend_id(), moved.pend_id());
    assert!(matches!(revoker.revoke(), Err(Error::Receiver)));
    assert_eq!(moved.release(), Err(Error::Receiver));
    next.release().unwrap();
    reclaim(pool, next.pend_id(), TurnMode::Slow).unwrap();
    funding.finish();
}

fn borrow_many(
    branch: PendLocator,
    held: &mut TurnAccess<'_>,
    count: usize,
) -> Result<std::vec::Vec<StorageBorrow>, Error> {
    (0..count)
        .map(|_| StorageBorrow::retain(branch, held))
        .collect()
}

#[test]
fn storage_saturation_preserves_share_transfer_derivation_and_release() {
    local::supply::<12>();
    let funding = fund_pend_pool::<u8>();
    let pool = funding.supply;
    let original = place();
    let destination = place();
    let (first, revoker) = issue(pool, original).unwrap();
    let child_slot = place();
    // The base and reserved plan contribution leave this many scoped borrows.
    let mut borrows = change(pool, first, original, |held| {
        borrow_many(first.pend, held, REFERENCE_LIMIT - 2)
    })
    .unwrap();
    assert_eq!(
        first.with_borrow(TurnMode::Slow, |_| ()),
        Err(Error::References)
    );
    let mut shares = std::vec::Vec::new();
    for _ in 0..REFERENCE_LIMIT {
        let receiver = place();
        shares.push(
            change(pool, first, receiver, |held| {
                deliver(first, held, receiver, DeliveryMode::Share)
            })
            .unwrap(),
        );
    }
    let (child, _) = change(pool, first, child_slot, |held| {
        derive(pool, child_slot, held, first, 3)
    })
    .unwrap();
    let moved = change(pool, first, destination, |held| {
        deliver(first, held, destination, DeliveryMode::Transfer)
    })
    .unwrap();
    assert_eq!(moved.pend_id(), first.pend_id());
    assert_eq!(first.release(), Err(Error::Exhausted));
    moved.release().unwrap();
    let source = shares[0];
    assert_eq!(
        source.with_borrow(TurnMode::Slow, |_| ()),
        Err(Error::References)
    );
    drop(borrows.pop().unwrap());
    source
        .with_borrow(TurnMode::Slow, |borrow| {
            assert_eq!(borrow.observe().unwrap().holdings, shares.len());
        })
        .unwrap();
    drop(borrows);
    let sweep = revoker.revoke().unwrap();
    assert!((0..12).any(|_| sweep.advance(TurnMode::Slow).unwrap() == SweepProgress::Settled));
    for share in shares {
        share.release().unwrap();
    }
    // The detached child still owes its parent until physical reclamation.
    child.release().unwrap();
    assert_eq!(
        reclaim(pool, first.pend_id(), TurnMode::Slow),
        Err(Error::References)
    );
    reclaim(pool, child.pend_id(), TurnMode::Slow).unwrap();
    reclaim(pool, first.pend_id(), TurnMode::Slow).unwrap();
    funding.finish();
}

#[test]
fn shut_preflight_pins_until_cancel_or_publication_and_only_exact_retirement_settles() {
    use crate::basis::{
        cage::{CageId, CageStorage, ObjectSlot},
        pend::{HoldingSlot, RecordCursor, RecordDiscovery, RootSupply, ShutPermit},
    };
    use crate::utils::{allocator::fund_pend_pool, sync::local};

    local::supply::<8>();
    let targets = fund_pend_pool::<CageId>();
    let observers = fund_pend_pool::<ShutPermit>();
    let original = Box::leak(Box::new(HoldingSlot::new()));
    let observer = Box::leak(Box::new(HoldingSlot::new()));
    let home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let published = home
        .directory()
        .publish_cage(
            Box::leak(Box::new(CageStorage::new())),
            Box::leak(Box::new(ObjectSlot::new())),
            TurnMode::Slow,
        )
        .unwrap();
    let (holding, revoker) = published
        .issue_bind(RootSupply::new(targets.supply, original), TurnMode::Slow)
        .unwrap();

    // Private authority cannot found a shared observation grant. Its refusal
    // must leave the actual supply and receiving position untouched.
    let private_funding = fund_pend_pool::<u8>();
    let pool = private_funding.supply;
    let private = place();
    let (private_holding, private_revoker) = issue(pool, private).unwrap();
    let available = observers.records.capacity().unwrap().free;
    assert!(matches!(
        private_revoker
            .issue_shut_observer(RootSupply::new(observers.supply, observer), TurnMode::Slow),
        Err(Error::DistributionClosed)
    ));
    assert_eq!(observers.records.capacity().unwrap().free, available);
    private_holding.release().unwrap();
    reclaim(pool, private_holding.pend_id(), TurnMode::Slow).unwrap();
    private_funding.finish();

    let mut reserved = std::vec::Vec::new();
    for _ in 0..available {
        let mut slot = None;
        observers.records.reserve(&mut slot).unwrap();
        reserved.push(slot.unwrap());
    }
    assert!(matches!(
        revoker.issue_shut_observer(RootSupply::new(observers.supply, observer), TurnMode::Slow,),
        Err(Error::Pool(
            crate::utils::allocator::treaty::pool::Error::Full
        ))
    ));
    for slot in reserved {
        slot.cancel().ok().unwrap();
    }
    assert_eq!(observers.records.capacity().unwrap().free, available);
    let (watch, _) = revoker
        .issue_shut_observer(RootSupply::new(observers.supply, observer), TurnMode::Slow)
        .unwrap();
    // A derived revoker qualifies through its parent, so it may still
    // appoint an independent observer of the child's own completed Shut.
    let slot = || &*Box::leak(Box::new(HoldingSlot::new()));
    let (child, revoke_child) = watch
        .derive_shut_observer(observers.supply, slot(), TurnMode::Slow)
        .unwrap();
    revoke_child.revoke().unwrap();
    let (late, _) = revoke_child
        .issue_shut_observer(RootSupply::new(observers.supply, slot()), TurnMode::Slow)
        .unwrap();
    let closed = late.shut_branch().unwrap();
    let mut work = TurnWorkspace::<1>::new();
    let mut pins = [None];
    let mut plan = work.plan_with_pins(&mut pins);
    closed.plan(&mut plan).unwrap();
    assert_eq!(
        plan.acquire(TurnMode::Slow, |held| closed.is_shut(held))
            .unwrap(),
        Ok(true)
    );
    for holding in [late, child] {
        holding.release().unwrap();
        observers
            .supply
            .test_record(holding.pend_id())
            .unwrap()
            .reclaim(TurnMode::Slow)
            .unwrap();
    }

    let branch = watch.shut_branch().unwrap();
    let mut joint = TurnWorkspace::<8>::new();
    let mut paired = [None, None];
    let mut plan = joint.plan_with_pins(&mut paired);
    watch.plan(&mut plan).unwrap();
    branch.plan(&mut plan).unwrap();
    let [first, second] = plan
        .acquire(TurnMode::Slow, |held| {
            let preparations = [
                branch.prepare_registration(held).unwrap(),
                branch.prepare_registration(held).unwrap(),
            ];
            let mut slot = 0usize;
            let accepted = preparations.map(|preparation| {
                let target = UseTarget::new::<ShutPermit>(
                    ptr::from_ref(observer).addr(),
                    Generation::FIRST,
                    slot,
                    Generation::FIRST,
                );
                slot += 1;
                let grant = watch.prepare_use(held, target).unwrap().publish(held);
                preparation.publish(held, grant)
            });
            // Neither the two observations nor the grant uses consume ordinary
            // borrow capacity after publication. A rejected third preflight does
            // not create a further member.
            let _target = borrow_many(holding.pend, held, REFERENCE_LIMIT - 2).unwrap();
            let _grants = borrow_many(watch.pend, held, REFERENCE_LIMIT - 2).unwrap();
            assert!(matches!(
                branch.prepare_registration(held),
                Err(Error::References)
            ));
            accepted
        })
        .unwrap();

    let mut work = TurnWorkspace::<1>::new();
    let mut pins = [const { None }; 1];
    let mut plan = work.plan_with_pins(&mut pins);
    branch.plan(&mut plan).unwrap();
    let prepared = plan
        .acquire(TurnMode::Slow, |held| branch.prepare_registration(held))
        .unwrap()
        .unwrap();

    let RecordDiscovery::Found(record) = published
        .discover_root(targets.supply, &mut RecordCursor::default(), 64)
        .unwrap()
    else {
        panic!("the original observed root remains discoverable");
    };
    assert_eq!(record.pend_id(), holding.pend_id());
    holding.release().unwrap();
    assert_eq!(record.reclaim(TurnMode::Slow), Err(Error::References));
    drop(prepared);
    for observation in [second, first] {
        assert_eq!(record.reclaim(TurnMode::Slow), Err(Error::References));
        let locator = observation.locator();
        let mut plan = joint.plan_with_pins(&mut paired);
        locator.branch().plan(&mut plan).unwrap();
        locator.grant().plan_retirement(&mut plan).unwrap();
        plan.acquire(TurnMode::Slow, |held| {
            locator.check(held).unwrap();
            observation.retire(held);
            assert_eq!(locator.check(held), Err(Error::Receiver));
        })
        .unwrap();
    }
    record.reclaim(TurnMode::Slow).unwrap();
    // No retained target survives merely because the observation grant is held.
    let mut plan = work.plan_with_pins(&mut pins);
    assert_eq!(branch.plan(&mut plan), Err(Error::Receiver));
    drop(plan);
    let RecordDiscovery::Found(record) = published
        .discover_root(observers.supply, &mut RecordCursor::default(), 64)
        .unwrap()
    else {
        panic!("the original observation root remains discoverable");
    };
    assert_eq!(record.pend_id(), watch.pend_id());
    watch.release().unwrap();
    record.reclaim(TurnMode::Slow).unwrap();
    assert_eq!(observers.records.capacity().unwrap().free, available);
    observers.finish();
    targets.finish();
}

#[test]
fn derived_branch_reclaims_its_index_entry_and_keeps_other_roots_independent() {
    local::supply::<12>();
    let funding = fund_pend_pool::<u8>();
    let pool = funding.supply;
    let storage = place();
    let (parent, revoke) = issue(pool, storage).unwrap();
    let children: [_; CHILDREN] = core::array::from_fn(|_| {
        let slot = place();
        let (holding, _) = change(pool, parent, slot, |held| {
            derive(pool, slot, held, parent, 3)
        })
        .unwrap();
        (slot, holding)
    });
    let extra = place();
    assert!(matches!(
        change(pool, parent, extra, |held| derive(
            pool, extra, held, parent, 1
        )),
        Err(Error::Capacity)
    ));
    let (removed, held) = children[0];
    held.release().unwrap();
    reclaim(pool, held.pend_id(), TurnMode::Slow).unwrap();

    let (next, _) = change(pool, parent, extra, |held| {
        derive(pool, extra, held, parent, 1)
    })
    .unwrap();
    change(pool, parent, storage, |held| {
        let mut node = parent.pend.get(held)?;
        assert_eq!(node.state.branch.detached_children, 0);
        let index = node.children();
        let first = index
            .next(&mut 0, super::index::EdgeState::Registered)
            .unwrap();
        assert_eq!(first.ordinal, 2);
        assert!(index.lookup(2) == Some((first.value, super::index::EdgeState::Registered)));
        assert!(index.lookup(1).is_none());
        Ok(())
    })
    .unwrap();
    assert_eq!(change(pool, next, extra, |held| next.resolve(held)), Ok(1));
    let sweep = revoke.revoke().unwrap();
    assert_eq!(
        change(pool, next, extra, |held| next.resolve(held)),
        Err(Error::Revoked)
    );
    assert!(matches!(
        change(pool, parent, removed, |held| derive(
            pool, removed, held, parent, 1
        )),
        Err(Error::Revoked)
    ));
    let (independent, _) = issue(pool, removed).unwrap();
    assert_eq!(
        change(pool, independent, removed, |held| independent.resolve(held)),
        Ok(7)
    );
    parent.release().unwrap();
    assert!(
        (0..3 * CHILDREN).any(|_| sweep.advance(TurnMode::Slow).unwrap() == SweepProgress::Settled)
    );
    let detached = || {
        parent
            .pend
            .inspect(|node| Ok(node.state.branch.detached_children))
            .unwrap()
    };
    assert_eq!(usize::from(detached()), CHILDREN);
    for (_, holding) in children.into_iter().skip(1) {
        holding.release().unwrap();
        reclaim(pool, holding.pend_id(), TurnMode::Slow).unwrap();
    }
    assert_eq!(detached(), 1);
    assert_eq!(
        reclaim(pool, parent.pend_id(), TurnMode::Slow),
        Err(Error::References)
    );
    next.release().unwrap();
    reclaim(pool, next.pend_id(), TurnMode::Slow).unwrap();
    assert_eq!(detached(), 0);
    reclaim(pool, parent.pend_id(), TurnMode::Slow).unwrap();
    independent.release().unwrap();
    reclaim(pool, independent.pend_id(), TurnMode::Slow).unwrap();
    funding.finish();
}

#[test]
fn last_parent_holding_does_not_revoke_an_installed_child() {
    local::supply::<12>();
    let funding = fund_pend_pool::<u8>();
    let pool = funding.supply;
    let parent_place = place();
    let child_place = place();
    let (parent, revoke) = issue(pool, parent_place).unwrap();
    let (child, _) = change(pool, parent, child_place, |held| {
        derive(pool, child_place, held, parent, 3)
    })
    .unwrap();

    parent.release().unwrap();
    change(pool, child, child_place, |held| {
        let original_parent = parent.pend.get(held)?;
        assert_eq!(original_parent.holding_count(), 0);
        assert_eq!(original_parent.check_open(), Ok(()));
        assert_eq!(child.resolve(held), Ok(3));
        Ok(())
    })
    .unwrap();

    revoke.revoke().unwrap();
    assert_eq!(
        change(pool, child, child_place, |held| child.resolve(held)),
        Err(Error::Revoked)
    );
    child.release().unwrap();
    reclaim(pool, child.pend_id(), TurnMode::Slow).unwrap();
    reclaim(pool, parent.pend_id(), TurnMode::Slow).unwrap();
    funding.finish();
}

#[test]
fn busy_receive_keeps_transfer_source_and_retries_exactly_once() {
    use crate::utils::sync::treaty::TurnAcquireError;
    use std::{sync::mpsc, thread};

    local::supply::<12>();
    let funding = fund_pend_pool::<u8>();
    let pool = funding.supply;
    let original = place();
    let destination = place();
    let (first, _) = issue(pool, original).unwrap();
    let (entered, waiting) = mpsc::channel();
    let (resume, done) = mpsc::channel();
    let locked = thread::spawn(move || {
        destination
            .test_state()
            .acquire(|_| {
                entered.send(()).unwrap();
                done.recv().unwrap();
            })
            .unwrap();
    });
    waiting.recv().unwrap();
    let busy = change(pool, first, destination, |held| {
        deliver(first, held, destination, DeliveryMode::Transfer)
    });
    resume.send(()).unwrap();
    locked.join().unwrap();
    assert!(matches!(busy, Err(Error::Acquire(TurnAcquireError::Busy))));
    assert_eq!(
        change(pool, first, destination, |held| first.resolve(held)),
        Ok(7)
    );
    let moved = change(pool, first, destination, |held| {
        deliver(first, held, destination, DeliveryMode::Transfer)
    })
    .unwrap();
    assert_eq!(moved.pend_id(), first.pend_id());
    assert_eq!(first.release(), Err(Error::Exhausted));
    moved.release().unwrap();
    reclaim(pool, first.pend_id(), TurnMode::Slow).unwrap();
    funding.finish();
}

#[test]
fn preparation_borrows_storage_and_publication_moves_retention_to_the_use() {
    local::supply::<12>();
    let funding = fund_pend_pool::<u8>();
    let pool = funding.supply;
    let original = place();
    let (holding, _) = issue(pool, original).unwrap();
    let target = UseTarget::new::<u8>(
        ptr::from_ref(original).addr(),
        Generation::FIRST,
        0usize,
        Generation::FIRST,
    );
    let borrows = change(pool, holding, original, |held| {
        borrow_many(holding.pend, held, REFERENCE_LIMIT - 3)
    })
    .unwrap();
    let prepared = change(pool, holding, original, |held| {
        holding.prepare_use(held, target)
    })
    .unwrap();
    assert!(matches!(
        change(pool, holding, original, |held| holding
            .prepare_use(held, target)),
        Err(Error::References)
    ));
    drop(prepared);
    let accepted = change(pool, holding, original, |held| {
        Ok(holding.prepare_use(held, target)?.publish(held))
    })
    .unwrap();
    holding.with_borrow(TurnMode::Slow, |_| ()).unwrap();
    drop(borrows);
    holding.release().unwrap();
    assert_eq!(
        reclaim(pool, holding.pend_id(), TurnMode::Slow),
        Err(Error::References)
    );
    let stale = accepted.locator();
    change(pool, holding, original, |held| {
        accepted.release(held);
        Ok(())
    })
    .unwrap();
    reclaim(pool, holding.pend_id(), TurnMode::Slow).unwrap();

    // A surviving locator cannot reach the old Node or a replacement
    // with the same target, slot and local use ordinal.
    let (next, _) = issue(pool, original).unwrap();

    let mut workspace = TurnWorkspace::<2>::new();
    let mut pins = [None];
    let mut plan = workspace.plan_with_pins(&mut pins);
    assert_eq!(stale.plan_retirement(&mut plan), Err(Error::Receiver));
    drop(plan);
    change(pool, next, original, |held| {
        let replacement = next.prepare_use(held, target)?.publish(held);
        assert_eq!(stale.registered(held), Err(Error::Protection));
        assert_eq!(stale.check_retirement(held), Err(Error::Protection));
        assert!(replacement.locator().registered(held)?);
        replacement.release(held);
        Ok(())
    })
    .unwrap();
    next.release().unwrap();
    reclaim(pool, next.pend_id(), TurnMode::Slow).unwrap();
    funding.finish();
}

#[test]
fn same_target_uses_unregister_only_the_original_registration() {
    use crate::utils::identity::treaty::Slot as IdentitySlot;

    local::supply::<12>();
    let funding = fund_pend_pool::<u8>();
    let pool = funding.supply;
    let original = place();
    let (holding, revoker) = issue(pool, original).unwrap();
    let target = UseTarget::new::<u8>(
        ptr::from_ref(original).addr(),
        Generation::FIRST,
        IdentitySlot::new(0).unwrap(),
        Generation::FIRST,
    );
    let (first_owner, second_owner) = change(pool, holding, original, |held| {
        Ok((
            holding.prepare_use(held, target)?.publish(held),
            holding.prepare_use(held, target)?.publish(held),
        ))
    })
    .unwrap();
    let first = first_owner.locator();
    let second = second_owner.locator();
    let replacement_owner = change(pool, holding, original, |held| {
        second_owner.release(held);
        assert_eq!(first.check_admission(held), Ok(()));
        assert_eq!(second.check_retirement(held), Err(Error::Receiver));
        let replacement = first.prepare_use(held, target)?.publish(held);
        assert_eq!(second.check_retirement(held), Err(Error::Receiver));
        assert_eq!(second.target(held), Ok(None));
        assert_eq!(first.target(held), Ok(Some(target)));
        assert_eq!(replacement.locator().target(held), Ok(Some(target)));
        assert_eq!(replacement.locator().check_admission(held), Ok(()));
        Ok(replacement)
    })
    .unwrap();

    let replacement = replacement_owner.locator();

    let sweep = revoker.revoke().unwrap();
    for expected in [first, replacement] {
        let Discovery::Use(candidate) = sweep.discover(TurnMode::Fast).unwrap() else {
            panic!("skipped a remaining registration for the same target");
        };
        assert!(candidate == expected);
        change(pool, holding, original, |held| {
            assert_eq!(candidate.check_admission(held), Err(Error::Revoked));
            assert!(candidate.check_handoff(held)?);
            candidate.acknowledge_handoff(held);
            Ok(())
        })
        .unwrap();
    }
    assert!(matches!(
        sweep.discover(TurnMode::Fast),
        Ok(Discovery::Scanned)
    ));
    holding.release().unwrap();
    assert_eq!(
        reclaim(pool, holding.pend_id(), TurnMode::Fast),
        Err(Error::References)
    );
    change(pool, holding, original, |held| {
        replacement_owner.release(held);
        assert_eq!(first.check_admission(held), Err(Error::Revoked));
        assert_eq!(replacement.check_retirement(held), Err(Error::Receiver));
        first_owner.release(held);
        Ok(())
    })
    .unwrap();

    assert!(matches!(
        sweep.discover(TurnMode::Fast),
        Ok(Discovery::Settled)
    ));
    reclaim(pool, holding.pend_id(), TurnMode::Fast).unwrap();

    let (next, _) = issue(pool, original).unwrap();
    assert_ne!(next.pend_id(), holding.pend_id());
    let mut workspace = TurnWorkspace::<2>::new();
    let mut pins = [const { None }; 1];
    let mut plan = workspace.plan_with_pins(&mut pins);
    assert_eq!(first.plan_retirement(&mut plan), Err(Error::Receiver));
    drop(plan);
    change(pool, next, original, |held| {
        let current = next.prepare_use(held, target)?.publish(held);
        let locator = current.locator();
        assert_eq!(locator.check_admission(held), Ok(()));
        current.release(held);
        Ok(())
    })
    .unwrap();
    next.release().unwrap();
    reclaim(pool, next.pend_id(), TurnMode::Fast).unwrap();
    funding.finish();
}

#[test]
fn handed_off_child_use_keeps_the_parent_edge_until_exact_unregister() {
    local::supply::<12>();
    let funding = fund_pend_pool::<u8>();
    let pool = funding.supply;
    let parent_slot = place();
    let (parent, revoker) = issue(pool, parent_slot).unwrap();
    let receiver = place();
    let (child, child_revoker) = change(pool, parent, receiver, |held| {
        derive(pool, receiver, held, parent, 3)
    })
    .unwrap();
    let target = UseTarget::new::<u8>(
        ptr::from_ref(receiver).addr(),
        Generation::FIRST,
        0usize,
        Generation::FIRST,
    );
    let owner = change(pool, child, receiver, |held| {
        Ok(child.prepare_use(held, target)?.publish(held))
    })
    .unwrap();
    let registration = owner.locator();
    // Child #1 and Use #1 coexist on the parent. The child's own Use
    // #1 has the same target. Only the exact original index may lose it.
    change(pool, child, parent_slot, |held| {
        let local = parent.prepare_use(held, target)?.publish(held);
        let key = local.locator();
        assert!(key != registration);
        assert_eq!(key.target(held)?, Some(target));
        assert_eq!(registration.target(held)?, Some(target));
        local.release(held);
        assert_eq!(key.target(held)?, None);
        assert!(
            parent.pend.get(held)?.children().lookup(1)
                == Some((child.pend, super::index::EdgeState::Registered))
        );
        assert_eq!(registration.target(held)?, Some(target));
        Ok(())
    })
    .unwrap();
    let borrow = change(pool, child, receiver, |held| {
        StorageBorrow::retain(child.pend, held)
    })
    .unwrap();
    child.release().unwrap();
    parent.release().unwrap();

    let sweep = revoker.revoke().unwrap();
    assert_eq!(child_revoker.revoke(), Err(Error::Revoked));
    assert_eq!(sweep.advance(TurnMode::Slow), Ok(SweepProgress::Pending));
    let Discovery::Use(found) = sweep.discover(TurnMode::Slow).unwrap() else {
        panic!("the child still owes its registered use");
    };
    assert!(found == registration);
    change(pool, child, receiver, |held| {
        assert!(found.check_handoff(held)?);
        found.acknowledge_handoff(held);
        assert!(!found.check_handoff(held)?);
        assert!(found.registered(held)?);
        Ok(())
    })
    .unwrap();
    assert_eq!(sweep.advance(TurnMode::Slow), Ok(SweepProgress::Pending));
    assert_eq!(
        reclaim(pool, child.pend_id(), TurnMode::Slow),
        Err(Error::References)
    );
    assert_eq!(
        reclaim(pool, parent.pend_id(), TurnMode::Slow),
        Err(Error::References)
    );

    change(pool, child, receiver, |held| {
        owner.release(held);
        assert!(!registration.registered(held)?);
        assert_eq!(registration.check_retirement(held), Err(Error::Receiver));
        Ok(())
    })
    .unwrap();
    assert_eq!(sweep.advance(TurnMode::Slow), Ok(SweepProgress::Pending));
    assert_eq!(sweep.advance(TurnMode::Slow), Ok(SweepProgress::Settled));
    // Neither edge remains discoverable. The actual child still retains its
    // parent until the independent borrow ends and the child retires.
    assert_eq!(
        reclaim(pool, child.pend_id(), TurnMode::Slow),
        Err(Error::References)
    );
    drop(borrow);
    assert_eq!(
        reclaim(pool, parent.pend_id(), TurnMode::Slow),
        Err(Error::References)
    );
    reclaim(pool, child.pend_id(), TurnMode::Slow).unwrap();
    let mut workspace = TurnWorkspace::<2>::new();
    let mut pins = [None];
    assert_eq!(
        registration.plan_retirement(&mut workspace.plan_with_pins(&mut pins)),
        Err(Error::Receiver)
    );
    reclaim(pool, parent.pend_id(), TurnMode::Slow).unwrap();
    funding.finish();
}

#[test]
fn stale_use_candidate_cannot_advance_past_an_unregistered_edge() {
    use crate::utils::identity::treaty::Slot as IdentitySlot;

    local::supply::<12>();
    let funding = fund_pend_pool::<u8>();
    let pool = funding.supply;
    let original = place();
    let (holding, revoker) = issue(pool, original).unwrap();
    let make_use = |index| {
        UseTarget::new::<u8>(
            ptr::from_ref(original).addr(),
            Generation::FIRST,
            IdentitySlot::new(index).unwrap(),
            Generation::FIRST,
        )
    };
    let owners: [RegisteredUse; 4] = change(pool, holding, original, |held| {
        let records = core::array::from_fn(|index| {
            holding
                .prepare_use(held, make_use(index))
                .unwrap()
                .publish(held)
        });
        assert!(matches!(
            holding.prepare_use(held, make_use(4)),
            Err(Error::Capacity)
        ));
        Ok(records)
    })
    .unwrap();
    let registrations = owners.each_ref().map(RegisteredUse::locator);
    let [first_owner, second_owner, third_owner, last_owner] = owners;
    assert!(
        make_use(0)
            .identity::<u16>(ptr::from_ref(original).addr(), Generation::FIRST)
            .is_none()
    );
    let extra = make_use(4);
    let replacement_owner = change(pool, holding, original, |held| {
        last_owner.release(held);
        Ok(registrations[0].prepare_use(held, extra)?.publish(held))
    })
    .unwrap();

    let replacement = replacement_owner.locator();
    let first = registrations[0];
    assert_eq!(
        change(pool, holding, original, |held| first.check_admission(held)),
        Ok(())
    );
    revoker.revoke().unwrap();
    let resumed = pool
        .test_record(holding.pend_id())
        .unwrap()
        .resume_revocation()
        .unwrap()
        .unwrap();
    let Discovery::Use(obsolete) = resumed.discover(TurnMode::Fast).unwrap() else {
        panic!("original first use was not discovered");
    };
    assert!(obsolete == first);
    std::thread::spawn(move || {
        let mut work = TurnWorkspace::<2>::new();
        let mut pins = [const { None }; 1];
        let mut plan = work.plan_with_pins(&mut pins);
        obsolete.plan_retirement(&mut plan).unwrap();
        plan.acquire(TurnMode::Fast, |held| first_owner.release(held))
            .unwrap();
    })
    .join()
    .unwrap();

    assert_eq!(
        change(pool, holding, original, |held| obsolete.check_handoff(held)),
        Ok(false)
    );

    // The first resource can be Busy while another use on this same parent
    // commits its handoff. The unaccepted edge stays discoverable.
    let Discovery::Use(delayed) = resumed.discover(TurnMode::Fast).unwrap() else {
        panic!("live use missing after concurrent removal");
    };
    assert!(delayed == registrations[1]);
    for (expected, target) in [
        (registrations[2], make_use(2)),
        (replacement, extra),
        (delayed, make_use(1)),
    ] {
        let Discovery::Use(candidate) = resumed.discover(TurnMode::Fast).unwrap() else {
            panic!("skipped the original next use");
        };
        assert!(candidate == expected);
        let mut work = TurnWorkspace::<1>::new();
        let mut pins = [const { None }; 1];
        let mut plan = work.plan_with_pins(&mut pins);
        candidate.plan_branch(&mut plan).unwrap();
        plan.acquire(TurnMode::Fast, |held| {
            assert_eq!(candidate.handoff_target(held), Ok(Some(target)));
            candidate.acknowledge_handoff(held);
            assert_eq!(candidate.handoff_target(held), Ok(None));
            assert_eq!(candidate.target(held), Ok(Some(target)));
        })
        .unwrap();
    }
    assert!(matches!(
        resumed.discover(TurnMode::Fast),
        Ok(Discovery::Scanned)
    ));
    holding.release().unwrap();
    assert_eq!(
        reclaim(pool, holding.pend_id(), TurnMode::Slow),
        Err(Error::References)
    );
    change(pool, holding, original, |held| {
        for owner in [second_owner, third_owner, replacement_owner] {
            owner.release(held);
        }
        Ok(())
    })
    .unwrap();

    reclaim(pool, holding.pend_id(), TurnMode::Slow).unwrap();
    let (new_holding, new_revoker) = issue(pool, original).unwrap();
    new_revoker.revoke().unwrap();
    assert!(matches!(
        resumed.discover(TurnMode::Fast),
        Err(Error::Receiver)
    ));
    assert!(matches!(
        pool.test_record(new_holding.pend_id())
            .unwrap()
            .resume_revocation()
            .unwrap()
            .unwrap()
            .discover(TurnMode::Fast),
        Ok(Discovery::Settled)
    ));
    new_holding.release().unwrap();
    reclaim(pool, new_holding.pend_id(), TurnMode::Slow).unwrap();
    funding.finish();
}

#[test]
fn derive_depth_limit_preserves_the_destination_and_checks_every_ancestor() {
    local::supply::<12>();
    let funding = fund_pend_pool::<u8>();
    let pool = funding.supply;
    let root = place();
    let (parent, revoke) = issue(pool, root).unwrap();
    let mut current = parent;
    let path: [_; MAX_DEPTH - 1] = core::array::from_fn(|_| {
        let receiver = place();
        let (child, _) = change(pool, current, receiver, |held| {
            derive(pool, receiver, held, current, 3)
        })
        .unwrap();
        current = child;
        (receiver, child)
    });
    let extra = place();
    assert!(matches!(
        change(pool, current, extra, |held| derive(
            pool, extra, held, current, 1
        )),
        Err(Error::Capacity),
    ));
    let (independent, _) = issue(pool, extra).unwrap();
    revoke.revoke().unwrap();
    assert_eq!(
        change(pool, current, extra, |held| current.resolve(held)),
        Err(Error::Revoked)
    );
    assert_eq!(
        change(pool, independent, extra, |held| independent.resolve(held)),
        Ok(7)
    );
    for (_, holding) in path.into_iter().rev() {
        holding.release().unwrap();
        reclaim(pool, holding.pend_id(), TurnMode::Slow).unwrap();
    }
    parent.release().unwrap();
    reclaim(pool, parent.pend_id(), TurnMode::Slow).unwrap();
    independent.release().unwrap();
    reclaim(pool, independent.pend_id(), TurnMode::Slow).unwrap();
    funding.finish();
}

#[test]
fn racing_derive_and_ancestor_close_has_one_protected_order() {
    use std::{sync::Barrier, thread};

    local::supply::<12>();
    let funding = fund_pend_pool::<u8>();
    let pool = funding.supply;
    let original = place();
    let receiver = place();
    let (parent, revoke) = issue(pool, original).unwrap();
    let start = Barrier::new(2);
    let outcome = thread::scope(|scope| {
        let issuer = scope.spawn(|| {
            local::supply::<8>();
            let mut workspace = TurnWorkspace::<5>::new();
            let mut pins = [const { None }; 1];
            let mut plan = workspace.plan_with_pins(&mut pins);
            parent.plan(&mut plan).unwrap();
            receiver.plan(&mut plan);
            pool.plan_publication(&mut plan);
            start.wait();
            plan.acquire(TurnMode::Slow, |held| {
                derive(pool, receiver, held, parent, 3)
            })
            .unwrap()
        });
        start.wait();
        let verdict = revoke.revoke();
        let outcome = issuer.join().unwrap();
        match verdict {
            Ok(_) => (),
            Err(Error::Acquire(crate::utils::sync::treaty::TurnAcquireError::Busy)) => {
                // Retry after the competing plan has released its real pin.
                revoke.revoke().unwrap();
            }
            Err(error) => panic!("unexpected revoke verdict: {error:?}"),
        }
        outcome
    });

    match outcome {
        Ok((child, _)) => {
            assert_eq!(
                change(pool, child, receiver, |held| child.resolve(held)),
                Err(Error::Revoked)
            );
            child.release().unwrap();
            reclaim(pool, child.pend_id(), TurnMode::Slow).unwrap();
        }
        Err(Error::Revoked) => {
            let (unrelated, _) = issue(pool, receiver).unwrap();
            unrelated.release().unwrap();
            reclaim(pool, unrelated.pend_id(), TurnMode::Slow).unwrap();
        }
        Err(other) => panic!("unexpected derive verdict: {other:?}"),
    }
    parent.release().unwrap();
    reclaim(pool, parent.pend_id(), TurnMode::Slow).unwrap();
    funding.finish();
}

#[test]
fn busy_child_preserves_its_cursor_and_allows_the_independent_use() {
    use crate::utils::identity::treaty::Slot as IdentitySlot;
    use crate::utils::sync::treaty::TurnAcquireError;
    use std::{sync::mpsc, thread};

    local::supply::<12>();
    let funding = fund_pend_pool::<u8>();
    let pool = funding.supply;
    let original = place();
    let child_slot = place();
    let (parent, revoke) = issue(pool, original).unwrap();
    let (child, _) = change(pool, parent, child_slot, |held| {
        derive(pool, child_slot, held, parent, 3)
    })
    .unwrap();
    let independent_owner = change(pool, parent, original, |held| {
        let prepared = parent.prepare_use(
            held,
            UseTarget::new::<u8>(
                ptr::from_ref(original).addr(),
                Generation::FIRST,
                IdentitySlot::new(0).unwrap(),
                Generation::FIRST,
            ),
        )?;
        Ok(prepared.publish(held))
    })
    .unwrap();
    let independent = independent_owner.locator();
    parent.release().unwrap();
    assert_eq!(
        change(pool, child, child_slot, |held| child.resolve(held)),
        Ok(3)
    );
    let sweep = revoke.revoke().unwrap();
    assert_eq!(
        change(pool, child, child_slot, |held| child.resolve(held)),
        Err(Error::Revoked)
    );
    let (entered, waiting) = mpsc::channel();
    let (resume, done) = mpsc::channel();
    let locked = thread::spawn(move || {
        child
            .pend
            .inspect(|_| {
                entered.send(()).unwrap();
                done.recv().unwrap();
                Ok(())
            })
            .unwrap();
    });
    waiting.recv().unwrap();
    let attempt = sweep.discover(TurnMode::Fast);
    let use_attempt = sweep.discover(TurnMode::Fast);
    resume.send(()).unwrap();
    locked.join().unwrap();

    assert!(matches!(
        attempt,
        Err(Error::Acquire(TurnAcquireError::Busy))
    ));
    let Discovery::Use(candidate) = use_attempt.unwrap() else {
        panic!("Busy child stopped an independent use");
    };
    assert!(candidate == independent);
    change(pool, parent, original, |held| {
        assert!(candidate.check_handoff(held)?);
        candidate.acknowledge_handoff(held);
        independent_owner.release(held);
        Ok(())
    })
    .unwrap();

    assert!(
        pool.test_record(child.pend_id())
            .unwrap()
            .resume_revocation()
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        sweep.discover(TurnMode::Fast),
        Ok(Discovery::Progress)
    ));
    assert!(
        pool.test_record(child.pend_id())
            .unwrap()
            .resume_revocation()
            .unwrap()
            .is_some()
    );
    assert!(matches!(
        sweep.discover(TurnMode::Fast),
        Ok(Discovery::Progress)
    ));
    child
        .with_borrow(TurnMode::Fast, |borrow| {
            assert!(matches!(
                sweep.discover(TurnMode::Fast),
                Ok(Discovery::Settled)
            ));
            assert_eq!(
                borrow.observe(),
                Ok(RecordObservation {
                    holdings: 1,
                    revoked: true,
                })
            );
            assert_eq!(
                reclaim(pool, child.pend_id(), TurnMode::Fast),
                Err(Error::Installed)
            );
            assert_eq!(
                reclaim(pool, parent.pend_id(), TurnMode::Fast),
                Err(Error::References)
            );
            child
                .pend
                .inspect(|node| {
                    assert_eq!(node.detached_parent().unwrap().id(), parent.pend_id());
                    Ok(())
                })
                .unwrap();
            child.release().unwrap();
            assert_eq!(
                pool.advance_child_reclamation(&mut RecordCursor::default(), 64, TurnMode::Fast),
                Err(Error::References)
            );
        })
        .unwrap();
    assert_eq!(
        pool.advance_child_reclamation(&mut RecordCursor::default(), 64, TurnMode::Fast),
        Ok(RetirementProgress::Found(child.pend_id()))
    );
    let (replacement, _) = issue(pool, child_slot).unwrap();
    assert_ne!(replacement.pend_id(), child.pend_id());
    assert_eq!(
        pool.advance_child_reclamation(&mut RecordCursor::default(), 64, TurnMode::Fast),
        Ok(RetirementProgress::End)
    );
    assert_eq!(child.release(), Err(Error::Receiver));
    replacement.release().unwrap();
    reclaim(pool, replacement.pend_id(), TurnMode::Fast).unwrap();
    reclaim(pool, parent.pend_id(), TurnMode::Slow).unwrap();
    funding.finish();
}

#[test]
fn use_target_preserves_the_owner_kind_and_full_generation_width() {
    use core::num::NonZeroU64;
    let slot = crate::utils::identity::treaty::Slot::new(0).unwrap();
    let wide = NonZeroU64::new(1 + u64::from(u32::MAX)).unwrap();
    let first = UseTarget::new::<u8>(7, Generation::FIRST, slot, Generation::FIRST);
    let later = UseTarget::new::<u8>(7, Generation::FIRST, slot, wide);
    assert_ne!(first, later);
    assert_eq!(
        first.identity::<u8>(7, Generation::FIRST),
        Some((slot, Generation::FIRST))
    );
    assert!(later.identity::<u8>(7, Generation::FIRST).is_none());
    assert_ne!(
        later,
        UseTarget::new::<u16>(7, Generation::FIRST, slot, wide)
    );
    assert_ne!(later, UseTarget::new::<u8>(7, wide, slot, wide));
}

#[test]
fn derivation_settles_once_only_after_successful_publication() {
    local::supply::<12>();
    let funding = fund_pend_pool::<u8>();
    let pool = funding.supply;
    let source = place();
    let receiver = place();
    let (parent, _) = issue(pool, source).unwrap();
    let mut completed = 0;

    let child = change(pool, parent, receiver, |held| {
        let proof = crate::basis::pend::Derivation::fixture(held, parent, 3, |_, holding| {
            assert_ne!(holding.pend_id(), parent.pend_id());
            completed += 1;
        });
        proof.commit(pool, receiver).map(|(holding, _)| holding)
    })
    .unwrap();
    assert_eq!(completed, 1);

    assert!(matches!(
        change(pool, parent, receiver, |held| {
            let proof =
                crate::basis::pend::Derivation::fixture(held, parent, 3, |_, _| completed += 1);
            proof.commit(pool, receiver)
        }),
        Err(Error::Installed)
    ));
    assert_eq!(completed, 1);

    child.release().unwrap();
    reclaim(pool, child.pend_id(), TurnMode::Slow).unwrap();
    parent.release().unwrap();
    reclaim(pool, parent.pend_id(), TurnMode::Slow).unwrap();
    funding.finish();
}

#[test]
fn check_group_refuses_a_missing_repeated_reversed_or_spent_prefix_without_an_edge() {
    local::supply::<16>();
    let funding = fund_pend_pool::<u8>();
    let pool = funding.supply;
    let edges = pool.scope().edge_pool();
    let available = edges.capacity().unwrap().free;
    let (left, _) = issue(pool, place()).unwrap();
    let (right, _) = issue(pool, place()).unwrap();
    let target = |index: usize| {
        UseTarget::new::<u8>(
            ptr::from_ref(pool).addr(),
            Generation::FIRST,
            index,
            Generation::FIRST,
        )
    };
    let mut workspace = TurnWorkspace::<{ 2 * (CHAIN_TURNS + 1) }>::new();
    let mut pins = [const { None }; 2 * MAX_DEPTH];
    let mut plan = workspace.plan_with_pins(&mut pins);
    left.plan(&mut plan).unwrap();
    right.plan(&mut plan).unwrap();
    plan.acquire(TurnMode::Fast, |held| {
        let a = left.prepare_use(held, target(0)).unwrap();
        let peer = right.prepare_use(held, target(1)).unwrap();
        let b = left
            .prepare_use_after(held, target(1), [&a, &peer].into_iter())
            .unwrap();
        let repeated = left.prepare_use(held, target(1)).unwrap();
        // A different branch on the same pool cannot supply the missing prefix.
        for bad in [[&peer, &b], [&a, &repeated], [&b, &a]] {
            assert_eq!(
                PreparedUse::check_group(held, bad.into_iter()),
                Err(Error::Receiver)
            );
        }
        for holding in [left, right] {
            let mut node = holding.pend.get(held).unwrap();
            assert!(node.uses().is_empty());
            assert_eq!(node.uses().next_ordinal(0), Ok(1));
        }
        PreparedUse::check_group(held, [&a, &peer, &b].into_iter()).unwrap();
        // Only the relative order on one branch matters.
        let owners = [peer, a, b].map(|entry| entry.publish(held));
        let [other, first, second] = owners.each_ref().map(RegisteredUse::locator);
        assert_eq!(first.target(held), Ok(Some(target(0))));
        assert_eq!(second.target(held), Ok(Some(target(1))));
        assert_eq!(other.target(held), Ok(Some(target(1))));
        let [b, a, c] = owners;
        for owner in [a, b, c] {
            owner.release(held);
        }
        // Even a completely drained index cannot reuse an earlier preparation.
        assert_eq!(
            PreparedUse::check_group(held, [&repeated].into_iter()),
            Err(Error::Receiver)
        );
        assert_eq!(left.pend.get(held).unwrap().uses().next_ordinal(0), Ok(3));
        assert_eq!(right.pend.get(held).unwrap().uses().next_ordinal(0), Ok(2));
    })
    .unwrap();
    assert_eq!(edges.capacity().unwrap().free, available);
    for holding in [left, right] {
        holding.release().unwrap();
        reclaim(pool, holding.pend_id(), TurnMode::Slow).unwrap();
    }
    funding.finish();
}

#[test]
fn paired_uses_share_capacity_and_check_both_branches_before_discovery() {
    local::supply::<16>();
    paired_uses(0);
    paired_uses(1);
}

fn paired_uses(first_cut: usize) {
    use crate::utils::allocator::treaty::pool::Error as PoolError;

    let first = fund_pend_pool::<u8>();
    let second = fund_pend_pool::<u16>();
    let edges = first.supply.scope().edge_pool();
    // Different typed record supplies still draw from the same edge pool.
    let peer = &*Box::leak(Box::new(PendPool::new(second.records, edges)));
    assert!(ptr::eq(first.supply.records(), first.records));
    assert!(ptr::eq(peer.records(), second.records));
    assert!(ptr::eq(peer.scope().edge_pool(), edges));
    let (left, revoke_left) = issue(first.supply, place()).unwrap();
    let (right, revoke_right) = peer
        .test_issue(Box::leak(Box::new(HoldingSlot::new())), 9)
        .unwrap();
    assert!(left.pend.has_permit::<u8>());
    assert!(!left.pend.has_permit::<u16>());
    assert!(right.pend.has_permit::<u16>());
    assert!(!right.pend.has_permit::<u8>());
    assert_ne!(left.pend_id(), right.pend_id());
    let target = UseTarget::new::<u8>(
        ptr::from_ref(first.supply).addr(),
        Generation::FIRST,
        0usize,
        Generation::FIRST,
    );
    let mut reserved = std::vec::Vec::new();
    loop {
        let mut slot = None;
        match edges.reserve(&mut slot) {
            Ok(()) => reserved.push(slot.unwrap()),
            Err(PoolError::Full) => break,
            Err(error) => panic!("reserve edge: {error:?}"),
        }
    }
    let publish = || {
        let mut work = TurnWorkspace::<{ 2 * (CHAIN_TURNS + 1) }>::new();
        let mut pins = [const { None }; 2 * MAX_DEPTH];
        let mut plan = work.plan_with_pins(&mut pins);
        left.plan(&mut plan).unwrap();
        right.plan(&mut plan).unwrap();
        plan.acquire(TurnMode::Fast, |held| {
            // Both individual preflights must succeed even on the first try.
            let pair = [
                left.prepare_use(held, target).unwrap(),
                right.prepare_use(held, target).unwrap(),
            ];
            PreparedUse::check_group(held, pair.iter())?;
            Ok::<_, Error>(pair.map(|entry| entry.publish(held)))
        })
        .unwrap()
    };
    reserved.pop().unwrap().cancel().ok().unwrap();
    assert!(matches!(publish(), Err(Error::Pool(PoolError::Full))));
    reserved.pop().unwrap().cancel().ok().unwrap();
    let owners = publish().unwrap();
    let keys = owners.each_ref().map(RegisteredUse::locator);
    assert!(keys[0] != keys[1]);
    left.release().unwrap();
    right.release().unwrap();

    let mut owners = Some(owners);
    let mut check = |expected, retire| {
        let mut work = TurnWorkspace::<{ 2 * CHAIN_TURNS }>::new();
        let mut pins = [const { None }; 2 * MAX_DEPTH];
        let mut plan = work.plan_with_pins(&mut pins);
        for key in keys {
            key.plan_admission(&mut plan).unwrap();
        }
        plan.acquire(TurnMode::Fast, |held| {
            assert_eq!(keys.map(|key| key.check_admission(held)), expected);
            if retire {
                let [first, second] = keys;
                let [a, b] = owners.take().unwrap();
                a.release(held);
                assert_eq!(first.target(held), Ok(None));
                assert_eq!(second.target(held), Ok(Some(target)));
                b.release(held);
                assert_eq!(second.target(held), Ok(None));
            }
        })
        .unwrap();
    };
    check([Ok(()), Ok(())], false);
    let revokers = [revoke_left, revoke_right];
    let first_sweep = revokers[first_cut].revoke().unwrap();
    let mut expected = [Ok(()); 2];
    expected[first_cut] = Err(Error::Revoked);
    check(expected, false);
    let other = 1 - first_cut;
    let other_sweep = revokers[other].revoke().unwrap();
    check([Err(Error::Revoked); 2], false);
    for (sweep, key) in [(first_sweep, keys[first_cut]), (other_sweep, keys[other])] {
        assert!(matches!(
            sweep.discover(TurnMode::Fast),
            Ok(Discovery::Use(found)) if found == key
        ));
    }
    check([Err(Error::Revoked); 2], true);

    for slot in reserved {
        slot.cancel().ok().unwrap();
    }
    reclaim(first.supply, left.pend_id(), TurnMode::Slow).unwrap();
    peer.test_record(right.pend_id())
        .unwrap()
        .reclaim(TurnMode::Slow)
        .unwrap();
    first.finish();
    second.finish();
}

#[test]
fn retained_use_outlives_the_submitter_and_failed_settlement_plan() {
    use crate::utils::sync::treaty::TurnLock;
    local::supply::<12>();
    let funding = fund_pend_pool::<u8>();
    let pool = funding.supply;
    let slot = place();
    let (holding, revoker) = issue(pool, slot).unwrap();
    let initial = funding.edges.capacity().unwrap().free;
    let target = UseTarget::new::<u8>(
        ptr::from_ref(slot).addr(),
        Generation::FIRST,
        0usize,
        Generation::FIRST,
    );
    let record = TurnLock::new(None::<RegisteredUse>);
    let mut ws = TurnWorkspace::<{ MAX_DEPTH + 5 }>::new();
    let mut pins = [const { None }; MAX_DEPTH];
    let mut plan = ws.plan_with_pins(&mut pins);
    holding.plan(&mut plan).unwrap();
    plan.insert(&record).unwrap();
    let key = plan
        .acquire(TurnMode::Slow, |held| {
            let owner = holding.prepare_use(held, target).unwrap().publish(held);
            let key = owner.locator();
            *held.access(&record).unwrap() = Some(owner);
            key
        })
        .unwrap();
    let sweep = revoker.revoke().unwrap();
    holding.release().unwrap();
    let Discovery::Use(found) = sweep.discover(TurnMode::Slow).unwrap() else {
        panic!("lost use")
    };
    assert!(found == key);
    let mut plan = ws.plan_with_pins(&mut pins);
    found.plan_branch(&mut plan).unwrap();
    plan.insert(&record).unwrap();
    plan.acquire(TurnMode::Slow, |held| {
        assert!(held.access(&record).unwrap().as_ref().unwrap().locator() == found);
        assert_eq!(found.handoff_target(held), Ok(Some(target)));
        found.acknowledge_handoff(held);
        // The retirement Turn omitted the pool. The durable owner stays put.
        assert!(found.check_retirement(held).is_err());
        assert_eq!(found.target(held), Ok(Some(target)));
    })
    .unwrap();
    assert!(matches!(
        sweep.discover(TurnMode::Slow),
        Ok(Discovery::Scanned)
    ));
    assert_eq!(
        reclaim(pool, holding.pend_id(), TurnMode::Slow),
        Err(Error::References)
    );
    assert_eq!(funding.edges.capacity().unwrap().free, initial - 1);
    let mut plan = ws.plan_with_pins(&mut pins);
    key.plan_retirement(&mut plan).unwrap();
    plan.insert(&record).unwrap();
    plan.acquire(TurnMode::Slow, |held| {
        key.check_retirement(held).unwrap();
        let owner = held.access(&record).unwrap().take().unwrap();
        assert!(owner.locator() == key);
        owner.release(held);
        assert_eq!(key.target(held), Ok(None));
    })
    .unwrap();
    assert_eq!(funding.edges.capacity().unwrap().free, initial);
    assert!(matches!(
        sweep.discover(TurnMode::Slow),
        Ok(Discovery::Settled)
    ));
    reclaim(pool, holding.pend_id(), TurnMode::Slow).unwrap();
    funding.finish();
}

#[test]
fn retirement_checks_both_pools_before_either_edge_leaves() {
    use crate::utils::identity::treaty::Slot as IdentitySlot;
    local::supply::<12>();
    let left = fund_pend_pool::<u8>();
    let right = fund_pend_pool::<u8>();
    let pools = [left.supply, right.supply];
    let slots = [place(), place()];
    let grants = [0, 1].map(|i| issue(pools[i], slots[i]).unwrap());
    let targets = [0, 1].map(|i| {
        UseTarget::new::<u8>(
            ptr::from_ref(slots[i]).addr(),
            Generation::FIRST,
            IdentitySlot::new(i).unwrap(),
            Generation::FIRST,
        )
    });
    let owners = [0, 1].map(|i| {
        change(pools[i], grants[i].0, slots[i], |held| {
            Ok(grants[i].0.prepare_use(held, targets[i])?.publish(held))
        })
        .unwrap()
    });
    let keys = owners.each_ref().map(RegisteredUse::locator);
    for (_, revoker) in &grants {
        revoker.revoke().unwrap();
    }
    let mut work = TurnWorkspace::<4>::new();
    let mut pins = [const { None }; 2];
    let mut plan = work.plan_with_pins(&mut pins);
    keys[0].plan_retirement(&mut plan).unwrap();
    keys[1].plan_branch(&mut plan).unwrap();
    plan.acquire(TurnMode::Slow, |held| {
        assert_eq!(keys[0].retirement_target(held), Ok(Some(targets[0])));
        assert!(matches!(
            keys[1].retirement_target(held),
            Err(Error::Pool(_))
        ));
        for i in 0..2 {
            assert_eq!(keys[i].target(held), Ok(Some(targets[i])));
        }
    })
    .unwrap();
    let mut plan = work.plan_with_pins(&mut pins);
    for key in keys {
        key.plan_retirement(&mut plan).unwrap();
    }
    plan.acquire(TurnMode::Slow, |held| {
        for i in 0..2 {
            assert_eq!(keys[i].retirement_target(held), Ok(Some(targets[i])));
        }
        for owner in owners {
            owner.release(held);
        }
        for key in keys {
            assert_eq!(key.target(held), Ok(None));
        }
    })
    .unwrap();
    for (pool, (grant, _)) in pools.into_iter().zip(grants) {
        grant.release().unwrap();
        reclaim(pool, grant.pend_id(), TurnMode::Slow).unwrap();
    }
    left.finish();
    right.finish();
}
