use super::{CageStorage, Cancel, CloseProgress, Error, LocalReceive};
use crate::utils::sync::treaty::TurnMode::Slow;
use std::boxed::Box;

#[test]
fn receive_group_capacity_failure_preserves_each_available_position() {
    let storage = Box::leak(Box::new(CageStorage::new()));
    let owner = storage.create().unwrap();
    let grant = owner.reserve().unwrap();
    assert_eq!(owner.reserve_initial(0), Err(Error::Capacity));
    assert_eq!(owner.reserve_initial(4), Err(Error::Capacity));

    let group = owner.reserve_initial(3).unwrap();
    let receipts = owner.receipts();
    assert_eq!(receipts.result(grant), Ok(None));
    assert_eq!(
        receipts.result(LocalReceive::from(group)),
        Err(Error::TypeMismatch)
    );
    assert_eq!(receipts.initial_result(group), Ok(None));
    assert_eq!(receipts.cancel(group), Ok(Cancel::Cancelled));
    assert_eq!(receipts.cancel(group), Ok(Cancel::Cancelled));
    assert_eq!(receipts.initial_result(group), Err(Error::Cancelled));
    receipts.forget(group).unwrap();

    let replacement = owner.reserve_initial(3).unwrap();
    assert_eq!(receipts.cancel(group), Err(Error::StaleReceive));
    assert_eq!(receipts.initial_result(replacement), Ok(None));
    receipts.cancel(grant).unwrap();
    receipts.forget(grant).unwrap();
    receipts.cancel(replacement).unwrap();
    receipts.forget(replacement).unwrap();
}

#[test]
fn close_returns_all_unpublished_group_positions_in_one_step() {
    let storage = Box::leak(Box::new(CageStorage::new()));
    let owner = storage.create().unwrap();
    let group = owner.reserve_initial(4).unwrap();
    owner.begin_close().unwrap();
    assert_eq!(owner.advance_close(Slow), Ok(CloseProgress::Pending));
    let receipts = owner.receipts();
    assert_eq!(receipts.initial_result(group), Err(Error::Cancelled));
    receipts.forget(group).unwrap();

    for _ in 0..12 {
        if owner.advance_close(Slow).unwrap() == CloseProgress::Retired {
            let next = storage.create().unwrap();
            assert_eq!(
                next.receipts().initial_result(group),
                Err(Error::StaleReceive)
            );
            assert!(next.reserve_initial(4).is_ok());
            return;
        }
    }
    panic!("the Cage did not retire after the original receipt was forgotten");
}

#[test]
fn resumed_close_preserves_the_cursor_and_cannot_act_on_the_next_generation() {
    let storage = Box::leak(Box::new(CageStorage::new()));
    let owner = storage.create().unwrap();
    let first = owner.reserve().unwrap();
    let second = owner.reserve_initial(3).unwrap();
    let receipts = owner.receipts();
    assert!(storage.resume_close().unwrap().is_none());

    owner.begin_close().unwrap();
    assert_eq!(owner.advance_close(Slow), Ok(CloseProgress::Pending));
    assert_eq!(receipts.result(first), Err(Error::Cancelled));
    assert_eq!(receipts.initial_result(second), Ok(None));

    owner.begin_close().unwrap();
    let resumed = storage.resume_close().unwrap().unwrap();
    assert_eq!(resumed.advance_close(Slow), Ok(CloseProgress::Pending));
    assert_eq!(receipts.initial_result(second), Err(Error::Cancelled));
    receipts.forget(second).unwrap();

    // Even a fully scanned table owes the first owner's receipt.
    for _ in 0..super::RECEIVES + super::HANDLES {
        assert_eq!(resumed.advance_close(Slow), Ok(CloseProgress::Pending));
    }
    assert_eq!(receipts.cancel(first), Ok(Cancel::Cancelled));
    receipts.forget(first).unwrap();
    assert_eq!(resumed.advance_close(Slow), Ok(CloseProgress::Retired));
    assert!(storage.resume_close().unwrap().is_none());

    let successor = storage.create().unwrap();
    let fresh = successor.reserve().unwrap();
    assert_eq!(resumed.advance_close(Slow), Err(Error::Gone));
    assert_eq!(owner.begin_close(), Err(Error::Gone));
    assert_eq!(receipts.result(first), Err(Error::Gone));
    assert_eq!(receipts.forget(fresh), Err(Error::StaleReceive));
    assert_eq!(successor.receipts().result(fresh), Ok(None));
    assert_eq!(successor.receipts().result(first), Err(Error::StaleReceive));
    successor.receipts().cancel(fresh).unwrap();
    successor.receipts().forget(fresh).unwrap();
}

#[test]
fn closing_source_refuses_distribution_but_preserves_use_receipts_and_release() {
    use crate::basis::pend::{
        self, DeliveryMode, HoldingSlot, RecordCursor, RecordDiscovery, RetirementProgress,
        RootSupply,
    };
    use crate::utils::sync::treaty::TurnWorkspace;

    crate::utils::sync::local::supply::<8>();
    let funding = crate::utils::allocator::fund_pend_pool::<super::CageId>();
    let supply = funding.supply;
    let owner = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let peer = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let root = Box::leak(Box::new(HoldingSlot::new()));
    let home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let published = home
        .directory()
        .publish_cage(
            Box::leak(Box::new(CageStorage::new())),
            Box::leak(Box::new(super::ObjectSlot::new())),
            Slow,
        )
        .unwrap();
    let (grant, _) = published
        .issue_bind(RootSupply::new(supply, root), Slow)
        .unwrap();
    let old = owner.reserve_grant(super::GrantModes::TRANSFER).unwrap();
    let stale = owner.delivery(old).unwrap();
    owner.receipts().cancel(old).unwrap();
    let mut work = TurnWorkspace::<5>::new();
    let mut pins = [const { None }; 4];
    let mut plan = work.plan_with_pins(&mut pins);
    grant.plan(&mut plan).unwrap();
    stale.plan(&mut plan);
    assert_eq!(
        plan.acquire(Slow, |held| stale.deliver(
            held,
            grant,
            DeliveryMode::Transfer
        ))
        .unwrap(),
        Err(Error::Cancelled)
    );
    owner.receipts().forget(old).unwrap();
    let receive = owner.reserve_grant(super::GrantModes::SHARE).unwrap();
    assert_eq!(old.slot(), receive.slot());
    assert_ne!(old, receive);
    let local = owner.delivery(receive).unwrap();
    let mut plan = work.plan_with_pins(&mut pins);
    grant.plan(&mut plan).unwrap();
    local.plan(&mut plan);
    let handle = plan
        .acquire(Slow, |held| {
            // Reuse cannot authorize the old destination or its old mode.
            assert_eq!(
                stale.deliver(held, grant, DeliveryMode::Transfer),
                Err(Error::StaleReceive)
            );
            // Equal output shape cannot bypass the original delivery policy.
            assert_eq!(
                local.deliver(held, grant, DeliveryMode::Transfer),
                Err(Error::TypeMismatch)
            );
            let permit = grant.resolve(held).unwrap();
            let proof =
                pend::Derivation::fixture(held, grant, permit, |_, _| panic!("refused derivative"));
            assert!(matches!(
                local.derive(proof, supply),
                Err(Error::TypeMismatch)
            ));
            let handle = local.deliver(held, grant, DeliveryMode::Share).unwrap();
            assert_eq!(
                local.deliver(held, grant, DeliveryMode::Share),
                Err(Error::Delivered)
            );
            handle
        })
        .unwrap();

    // Discover an exact source and target before closure wins the commit race.
    let mut plan = work.plan();
    owner.reference().plan(&mut plan);
    let source = plan
        .acquire(Slow, |held| {
            owner
                .reference()
                .holding::<super::CageId>(held, handle, None)
                .unwrap()
        })
        .unwrap();
    let reserved = peer.reserve().unwrap();
    let target = peer.delivery(reserved).unwrap();
    let mut work = TurnWorkspace::<7>::new();
    let mut pins = [const { None }; 4];
    let mut plan = work.plan_with_pins(&mut pins);
    source.plan(&mut plan).unwrap();
    grant.plan(&mut plan).unwrap();
    target.plan(&mut plan);
    supply.plan_publication(&mut plan);
    owner.begin_close().unwrap();
    let subject = published.reference().unwrap();
    plan.acquire(Slow, |held| {
        let permit = source.resolve(held).unwrap();
        assert_eq!(permit, subject.id());
        for mode in [DeliveryMode::Share, DeliveryMode::Transfer] {
            assert_eq!(
                target.deliver(held, source, mode),
                Err(Error::Pend(pend::Error::DistributionClosed))
            );
        }
        assert!(matches!(
            target.derive(
                crate::basis::pend::Derivation::fixture(held, source, permit, |_, _| {}),
                supply,
            ),
            Err(Error::Pend(pend::Error::DistributionClosed))
        ));
        // The open direct source can still fill the same reservation and child record.
        target
            .derive(
                crate::basis::pend::Derivation::fixture(held, grant, permit, |_, _| {}),
                supply,
            )
            .unwrap();
    })
    .unwrap();
    assert_eq!(owner.receipts().result(receive), Ok(Some(handle)));
    let received = peer.receipts().result(reserved).unwrap().unwrap();
    grant
        .with_borrow(Slow, |borrow| {
            assert_eq!(borrow.observe().unwrap().holdings, 2)
        })
        .unwrap();
    source.release().unwrap();
    grant
        .with_borrow(Slow, |borrow| {
            assert_eq!(borrow.observe().unwrap().holdings, 1)
        })
        .unwrap();
    crate::cross::holding::CageSource::from_owner(&peer)
        .release(received, Slow)
        .unwrap();
    let mut cursor = RecordCursor::default();
    assert!(matches!(
        supply.advance_child_reclamation(&mut cursor, 64, Slow),
        Ok(RetirementProgress::Found(_))
    ));
    grant.release().unwrap();
    let RecordDiscovery::Found(record) = published
        .discover_root(supply, &mut RecordCursor::default(), 64)
        .unwrap()
    else {
        panic!("original Cage root remains discoverable");
    };
    assert_eq!(record.pend_id(), grant.pend_id());
    record.reclaim(Slow).unwrap();
    funding.finish();
}

#[test]
fn closing_the_publisher_seals_external_descendants_and_returns_custody_before_reclaim() {
    use crate::basis::pend::{
        self, DeliveryMode, HoldingSlot, RecordCursor, RecordDiscovery, RootSupply,
    };
    use crate::utils::sync::treaty::TurnWorkspace;

    crate::utils::sync::local::supply::<8>();
    let funding = crate::utils::allocator::fund_pend_pool::<super::CageId>();
    let supply = funding.supply;
    let storage = Box::leak(Box::new(CageStorage::new()));
    let slot = Box::leak(Box::new(super::ObjectSlot::new()));
    let home = storage.create().unwrap();
    let child_storage = Box::leak(Box::new(CageStorage::new()));
    let published = home
        .directory()
        .publish_cage(child_storage, slot, Slow)
        .unwrap();
    let subject = published.reference().unwrap();
    let root_slot = Box::leak(Box::new(HoldingSlot::new()));
    let leaf_slot = Box::leak(Box::new(HoldingSlot::new()));
    let (root, _) = published
        .issue_bind(RootSupply::new(supply, root_slot), Slow)
        .unwrap();
    // The publisher has a different Cage with the same first generation.
    // A failed delegation must preserve both the source and receiver.
    assert!(matches!(
        home.reference().derive_bind(root, supply, leaf_slot, Slow),
        Err(Error::WrongAudience)
    ));
    let (leaf, _) = subject.derive_bind(root, supply, leaf_slot, Slow).unwrap();
    let unused = Box::leak(Box::new(HoldingSlot::new()));
    let receiver = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let receive = receiver.reserve().unwrap();
    let target = receiver.delivery(receive).unwrap();

    let mut work = TurnWorkspace::<6>::new();
    let mut pins = [const { None }; 4];
    let mut plan = work.plan_with_pins(&mut pins);
    leaf.plan(&mut plan).unwrap();
    target.plan(&mut plan);
    // Shut must complete even while another executor holds an original Root.
    let mut occupied = TurnWorkspace::<1>::new();
    let mut root_plan = occupied.plan();
    published.origin().plan(&mut root_plan);
    root_plan
        .acquire(Slow, |_| {
            std::thread::scope(|s| s.spawn(|| home.begin_close()).join().unwrap())
        })
        .unwrap()
        .unwrap();
    plan.acquire(Slow, |held| {
        assert_eq!(leaf.resolve(held).unwrap(), subject.id());
        for mode in [DeliveryMode::Share, DeliveryMode::Transfer] {
            assert_eq!(
                target.deliver(held, leaf, mode),
                Err(Error::Pend(pend::Error::DistributionClosed))
            );
        }
    })
    .unwrap();
    assert!(matches!(
        subject.derive_bind(leaf, supply, unused, Slow),
        Err(Error::Pend(pend::Error::DistributionClosed))
    ));
    assert!(matches!(
        published.issue_bind(RootSupply::new(supply, unused), Slow),
        Err(Error::Pend(pend::Error::DistributionClosed))
    ));
    assert_eq!(receiver.receipts().result(receive), Ok(None));

    // Seal still admits ordinary use. The domain keeps its exact registration.
    let mut plan = work.plan_with_pins(&mut pins);
    leaf.plan(&mut plan).unwrap();
    let use_target = pend::UseTarget::new::<super::CageId>(
        0,
        super::Generation::FIRST,
        0usize,
        super::Generation::FIRST,
    );
    let mut accepted = Some(
        plan.acquire(Slow, |held| {
            Ok::<_, pend::Error>(leaf.prepare_use(held, use_target)?.publish(held))
        })
        .unwrap()
        .unwrap(),
    );
    let registered = accepted.as_ref().unwrap().locator();
    let close = storage.resume_close().unwrap().unwrap();
    let mut handed_off = false;
    for _ in 0..64 {
        match close.advance_close(Slow).unwrap() {
            CloseProgress::AwaitUse(sweep) => {
                assert_eq!(sweep.pend_id(), root.pend_id());
                assert!(slot.returned().unwrap().is_none());
                let pend::Discovery::Use(original) = sweep.discover(Slow).unwrap() else {
                    panic!("lost registered use")
                };
                assert!(original == registered);
                let mut plan = work.plan_with_pins(&mut pins);
                registered.plan_retirement(&mut plan).unwrap();
                plan.acquire(Slow, |held| {
                    assert!(registered.check_handoff(held).unwrap());
                    registered.acknowledge_handoff(held);
                    accepted
                        .take()
                        .expect("original resource registration")
                        .release(held);
                })
                .unwrap();

                handed_off = true;
            }
            CloseProgress::Retired => break,
            CloseProgress::Pending => {}
        }
    }
    assert!(handed_off);
    let replacement = storage.create().unwrap();
    let returned = slot.returned().unwrap().unwrap();
    let child = returned.take().unwrap();
    assert!(child.reference() == subject);
    assert!(returned.take().is_err());
    assert_eq!(
        returned.retire(Slow),
        Err(Error::Pend(pend::Error::References))
    );
    let mut plan = work.plan_with_pins(&mut pins);
    leaf.plan(&mut plan).unwrap();
    plan.acquire(Slow, |held| {
        assert!(matches!(leaf.resolve(held), Err(pend::Error::Revoked)))
    })
    .unwrap();
    leaf.release().unwrap();
    let RecordDiscovery::Found(record) = supply
        .discover_child(&mut RecordCursor::default(), 64)
        .unwrap()
    else {
        panic!("original derived Cage grant remains discoverable");
    };
    assert_eq!(record.pend_id(), leaf.pend_id());
    record.reclaim(Slow).unwrap();
    root.release().unwrap();
    let RecordDiscovery::Found(record) = returned
        .discover_root(supply, &mut RecordCursor::default(), 64)
        .unwrap()
    else {
        panic!("returned Cage retains its original root");
    };
    assert_eq!(record.pend_id(), root.pend_id());
    record.reclaim(Slow).unwrap();
    returned.retire(Slow).unwrap();
    let fresh = replacement
        .directory()
        .publish_cage(Box::leak(Box::new(CageStorage::new())), slot, Slow)
        .unwrap();
    assert!(returned.take().is_err());
    assert!(returned.retire(Slow).is_err());
    assert!(published.revoke(Slow).is_err());
    let (grant, _) = fresh
        .issue_bind(RootSupply::new(supply, unused), Slow)
        .unwrap();
    grant.release().unwrap();
    let RecordDiscovery::Found(record) = fresh
        .discover_root(supply, &mut RecordCursor::default(), 64)
        .unwrap()
    else {
        panic!("fresh Cage retains its own root");
    };
    assert_eq!(record.pend_id(), grant.pend_id());
    record.reclaim(Slow).unwrap();
    funding.finish();
}

#[test]
fn nested_publication_requires_the_current_directory_owner_and_fresh_child_storage() {
    crate::utils::sync::local::supply::<5>();
    let space = || &*Box::leak(Box::new(CageStorage::new()));
    let position = || &*Box::leak(Box::new(super::ObjectSlot::new()));
    let outer = space();
    let owner = outer.create().unwrap();
    let child_slot = position();
    let child = owner
        .directory()
        .publish_cage(space(), child_slot, Slow)
        .unwrap();
    let nested = child.directory().unwrap();
    let grandchild_slot = position();
    assert!(matches!(
        nested.publish_cage(outer, grandchild_slot, Slow),
        Err(Error::Installed)
    ));
    let private_grandchild = space().prepare_private().unwrap();
    let identity = private_grandchild.id();
    let (private_grandchild, failure) =
        match nested.publish_private(private_grandchild, child_slot, Slow) {
            Ok(_) => panic!("occupied object slot accepted a second child"),
            Err(rejected) => rejected,
        };
    assert_eq!(failure, Error::Installed);
    assert_eq!(private_grandchild.id(), identity);
    let grandchild = nested
        .publish_private(private_grandchild, grandchild_slot, Slow)
        .map_err(|(_, error)| error)
        .unwrap();
    let original = grandchild.reference().unwrap();
    let next_space = space();
    let next_position = position();

    child.seal(Slow).unwrap();
    assert!(matches!(
        nested.publish_cage(next_space, next_position, Slow),
        Err(Error::Pend(crate::basis::pend::Error::DistributionClosed))
    ));
    child.revoke(Slow).unwrap();
    assert_eq!(child.advance(Slow), Ok(super::ObjectProgress::Detached));
    let returned = child_slot.returned().unwrap().unwrap();
    let private = returned.take().unwrap();
    returned.retire(Slow).unwrap();
    assert!(
        nested
            .publish_cage(next_space, next_position, Slow)
            .is_err()
    );
    // The returned private owner preserves its own hosted objects.
    let second = private
        .directory()
        .publish_cage(next_space, next_position, Slow)
        .unwrap();
    assert!(original != second.reference().unwrap());
    private.begin_close().unwrap();
    for _ in 0..32 {
        if private.advance_close(Slow).unwrap() == CloseProgress::Retired {
            break;
        }
    }
    let returned = grandchild_slot.returned().unwrap().unwrap();
    assert!(returned.take().unwrap().reference() == original);
    returned.retire(Slow).unwrap();
    let second_return = next_position.returned().unwrap().unwrap();
    second_return.take().unwrap();
    second_return.retire(Slow).unwrap();
}

#[test]
fn one_local_generation_cannot_identify_another_object_or_a_later_return() {
    use super::{ObjectProgress, ObjectSlot};
    use crate::utils::sync::treaty::TurnWorkspace;

    let space = || &*Box::leak(Box::new(CageStorage::new()));
    let slot = || &*Box::leak(Box::new(ObjectSlot::new()));
    let owner = space().create().unwrap();
    let first = slot();
    let second = slot();
    let left = owner
        .directory()
        .publish_cage(space(), first, Slow)
        .unwrap();
    let right = owner
        .directory()
        .publish_cage(space(), second, Slow)
        .unwrap();
    let right_id = right.reference().unwrap();
    let left_key = first.object_key(left.origin()).unwrap();
    assert!(left_key == left.object_key());
    assert!(left_key != right.object_key());
    let mut work = TurnWorkspace::<2>::new();
    let mut plan = work.plan();
    left.plan_custody(&mut plan);
    right.plan_custody(&mut plan);
    plan.acquire(Slow, |held| {
        assert!(matches!(first.object_key(right.origin()), Err(Error::Gone)));
        assert!(matches!(second.object_key(left.origin()), Err(Error::Gone)));
        assert!(right.resident(held).unwrap().reference() == right_id);
    })
    .unwrap();

    left.revoke(Slow).unwrap();
    assert_eq!(left.advance(Slow), Ok(ObjectProgress::Detached));
    assert!(second.returned().unwrap().is_none());
    assert!(right.reference().unwrap() == right_id);
    let stale = first.returned().unwrap().unwrap();
    let mut plan = work.plan();
    left_key.plan(&mut plan);
    plan.acquire(Slow, |held| {
        assert!(matches!(left_key.resident_mut(held), Err(Error::Gone)));
        assert!(left.retained_mut(held).is_ok());
    })
    .unwrap();
    assert!(matches!(
        left.take_returned_if(|_| false),
        Err(Error::Pending)
    ));
    let returned = stale.take().unwrap();
    stale.retire(Slow).unwrap();
    let replacement = owner
        .directory()
        .publish_cage(space(), first, Slow)
        .unwrap();
    let fresh_id = replacement.reference().unwrap();
    assert!(fresh_id != returned.reference());
    let mut plan = work.plan();
    left_key.plan(&mut plan);
    plan.acquire(Slow, |held| {
        assert!(matches!(left_key.resident_mut(held), Err(Error::Gone)));
        assert!(matches!(left.retained_mut(held), Err(Error::Gone)));
        assert!(replacement.resident(held).unwrap().reference() == fresh_id);
    })
    .unwrap();
    assert!(left.revoke(Slow).is_err());
    assert_eq!(left.advance(Slow), Err(Error::Gone));
    replacement.revoke(Slow).unwrap();
    assert_eq!(replacement.advance(Slow), Ok(ObjectProgress::Detached));
    assert!(matches!(
        left.take_returned_if(|_| panic!("later return")),
        Err(Error::Gone)
    ));
    assert!(matches!(stale.take(), Err(Error::Gone)));
    assert_eq!(stale.retire(Slow), Err(Error::Gone));
    let fresh = first.returned().unwrap().unwrap();
    assert!(fresh.take().unwrap().reference() == fresh_id);
    assert_eq!(stale.retire(Slow), Err(Error::Gone));
    fresh.retire(Slow).unwrap();
    right.revoke(Slow).unwrap();
    assert_eq!(right.advance(Slow), Ok(ObjectProgress::Detached));
    let original = second.returned().unwrap().unwrap();
    assert!(original.take().unwrap().reference() == right_id);
    original.retire(Slow).unwrap();
}

#[test]
fn an_exhausted_handle_group_is_not_a_temporary_capacity_failure() {
    use crate::basis::pend::HoldingPosition;

    let storage = Box::leak(Box::new(CageStorage::new()));
    let owner = storage.create().unwrap();
    storage
        .state
        .acquire(|state| {
            for handle in &mut state.positions.resident.handles[..3] {
                *handle = HoldingPosition::EXHAUSTED;
            }
        })
        .unwrap();

    // The one remaining resident position plus a possible two-position
    // Segment cannot ever supply four distinct handles in this generation.
    assert_eq!(owner.reserve_initial(4), Err(Error::IdentityExhausted));
    assert_eq!(owner.reserve_initial(3), Err(Error::Capacity));
    storage
        .state
        .acquire(|state| {
            assert!(
                state
                    .receive_positions()
                    .all(|entry| entry.generation.is_none())
            );
            assert_eq!(
                state.positions.resident.handles[3].next_generation(),
                Ok(super::Generation::FIRST)
            );
        })
        .unwrap();
    let receive = owner.reserve().unwrap();
    let receipts = owner.receipts();
    assert_eq!(receipts.cancel(receive), Ok(Cancel::Cancelled));
    receipts.forget(receive).unwrap();
}

#[test]
fn the_original_segment_changes_capacity_but_not_retired_generations() {
    use super::Generation;
    use crate::basis::pend::HoldingPosition;
    use crate::utils::allocator::with_cage_segment_pool;

    crate::utils::sync::local::supply::<8>();
    with_cage_segment_pool(|pool| {
        let storage = Box::leak(Box::new(CageStorage::new()));
        let owner = storage.create().unwrap();
        let cage = owner.reference();
        storage
            .state
            .acquire(|state| {
                for handle in state.handle_positions() {
                    *handle = HoldingPosition::EXHAUSTED;
                }
            })
            .unwrap();
        assert_eq!(owner.reserve_initial(2), Err(Error::Capacity));
        owner.supply(pool, Slow).unwrap();
        let group = owner.reserve_initial(2).unwrap();
        assert_eq!(owner.reserve(), Err(Error::Capacity));
        let receipts = owner.receipts();
        assert_eq!(receipts.cancel(group), Ok(Cancel::Cancelled));
        receipts.forget(group).unwrap();

        storage
            .state
            .acquire(|state| {
                for handle in state.handle_positions() {
                    *handle = HoldingPosition::EXHAUSTED;
                }
            })
            .unwrap();
        assert_eq!(owner.reserve(), Err(Error::IdentityExhausted));

        storage
            .state
            .acquire(|state| {
                for receive in state.receive_positions() {
                    receive.generation = Some(Generation::LAST);
                }
                for binding in state.binding_positions() {
                    *binding = Some(Generation::LAST);
                }
                assert_eq!(
                    cage.allocate_binding(state).err(),
                    Some(Error::IdentityExhausted)
                );
            })
            .unwrap();
        assert_eq!(owner.reserve(), Err(Error::IdentityExhausted));

        owner.begin_close().unwrap();
        for _ in 0..32 {
            if owner.advance_close(Slow).unwrap() == CloseProgress::Retired {
                return;
            }
        }
        panic!("exhausted positions must not block original Segment return");
    });
}

#[test]
fn wire_words_name_exact_holdings_only_in_their_original_cage() {
    use crate::basis::pend::{DeliveryMode, HoldingSlot, RootSupply};
    use crate::cross::holding::{CageSource, SourceError};
    use crate::utils::sync::treaty::TurnWorkspace;

    crate::utils::sync::local::supply::<8>();
    let funding = crate::utils::allocator::fund_pend_pool::<super::CageId>();
    let home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let published = home
        .directory()
        .publish_cage(
            Box::leak(Box::new(CageStorage::new())),
            Box::leak(Box::new(super::ObjectSlot::new())),
            Slow,
        )
        .unwrap();
    let root = Box::leak(Box::new(HoldingSlot::new()));
    let (grant, _) = published
        .issue_bind(RootSupply::new(funding.supply, root), Slow)
        .unwrap();
    let original_storage = Box::leak(Box::new(CageStorage::new()));
    let owner = original_storage.create().unwrap();
    let other = Box::leak(Box::new(CageStorage::new())).create().unwrap();

    let install = |owner: &super::CageOwner, stale: Option<super::Delivery>| {
        let receive = owner.reserve().unwrap();
        let target = owner.delivery(receive).unwrap();
        let mut work = TurnWorkspace::<5>::new();
        let mut pins = [const { None }; 4];
        let mut plan = work.plan_with_pins(&mut pins);
        grant.plan(&mut plan).unwrap();
        target.plan(&mut plan);
        let handle = plan
            .acquire(Slow, |held| {
                if let Some(previous) = stale {
                    assert_eq!(
                        previous.deliver(held, grant, DeliveryMode::Transfer),
                        Err(Error::Gone)
                    );
                }
                target.deliver(held, grant, DeliveryMode::Share).unwrap()
            })
            .unwrap();
        (receive, handle, target)
    };

    use crate::cross::holding::{Admission, CAGE_AUTHORITY_TURNS, HoldingSource};
    let discover = |owner: &super::CageOwner, handle| {
        HoldingSource::<super::CageId>::from((CageSource::from_owner(owner), handle))
            .discover()
            .unwrap()
    };
    let resolve = |source: &Admission<super::CageId>| {
        let mut work = TurnWorkspace::<CAGE_AUTHORITY_TURNS>::new();
        let mut pins = [const { None }; crate::basis::pend::HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        source.plan_authority(&mut plan).unwrap();
        plan.acquire(Slow, |held| source.holding(held)).unwrap()
    };
    let identity = |owner: &super::CageOwner, handle| {
        let access = resolve(&discover(owner, handle)).unwrap();
        assert_eq!(access.pend_id(), grant.pend_id());
        access.identity()
    };
    let (original_receipt, original, old_destination) = install(&owner, None);
    let captured = discover(&owner, original);
    let initial = identity(&owner, original);
    assert!(initial == identity(&owner, original));
    let first = owner.expose_handle(original).unwrap();
    assert_eq!(owner.expose_handle(original), Ok(first));
    assert_eq!(
        CageSource::from_owner(&owner).resolve_wire(first),
        Ok(original)
    );
    assert_eq!(
        CageSource::from_owner(&other).resolve_wire(first),
        Err(SourceError::Cage(Error::StaleHandle))
    );
    let (other_receipt, other_handle, _) = install(&other, None);
    assert_eq!(other.expose_handle(other_handle), Ok(first));
    assert!(initial != identity(&other, other_handle));
    assert_eq!(
        CageSource::from_owner(&other).resolve_wire(first),
        Ok(other_handle)
    );

    let stale = owner.reference().prepare_release(original).unwrap();
    CageSource::from_owner(&owner)
        .release(original, Slow)
        .unwrap();
    assert_eq!(
        owner.receipts().result(original_receipt),
        Ok(Some(original))
    );
    assert_eq!(
        CageSource::from_owner(&owner).resolve_wire(first),
        Err(SourceError::Cage(Error::StaleHandle))
    );
    let (next_receipt, next, _) = install(&owner, None);
    assert_eq!(next.0.slot(), original.0.slot());
    assert_ne!(next.0.generation(), original.0.generation());
    // The same Pend is back at the same index, with a new generation.
    assert!(matches!(
        resolve(&captured),
        Err(SourceError::Cage(Error::StaleHandle))
    ));
    assert!(initial != identity(&owner, next));
    // The local key in the receipt must not be resolved as a live handle.
    assert_eq!(
        owner.receipts().result(original_receipt),
        Ok(Some(original))
    );
    assert_eq!(owner.expose_handle(original), Err(Error::StaleHandle));
    owner.receipts().forget(original_receipt).unwrap();
    let mut work = TurnWorkspace::<3>::new();
    let mut pins = [const { None }; 1];
    let mut plan = work.plan_with_pins(&mut pins);
    stale.plan(&mut plan).unwrap();
    assert_eq!(
        plan.acquire(Slow, |held| stale.settle(held, None)).unwrap(),
        Err(Error::StaleHandle)
    );
    grant
        .with_borrow(Slow, |borrow| {
            assert_eq!(borrow.observe().unwrap().holdings, 3);
        })
        .unwrap();
    let second = owner.expose_handle(next).unwrap();
    assert_ne!(second, first);
    assert_eq!(
        CageSource::from_owner(&owner).resolve_wire(first),
        Err(SourceError::Cage(Error::StaleHandle))
    );
    assert_eq!(
        CageSource::from_owner(&owner).resolve_wire(second),
        Ok(next)
    );
    CageSource::from_owner(&owner).release(next, Slow).unwrap();
    owner.receipts().forget(next_receipt).unwrap();
    owner.begin_close().unwrap();
    assert!((0..16).any(|_| owner.advance_close(Slow).unwrap() == CloseProgress::Retired));

    let replacement = original_storage.create().unwrap();
    let (receipt, newest, _) = install(&replacement, Some(old_destination));
    // Only the Cage epoch distinguishes these two installations.
    assert_eq!(newest.0.slot(), original.0.slot());
    assert_eq!(newest.0.generation(), original.0.generation());
    // Even the local handle key is now identical. A delayed operation
    // must check the captured Cage generation before following its Pend.
    assert!(matches!(
        resolve(&captured),
        Err(SourceError::Cage(Error::Gone))
    ));
    assert!(initial != identity(&replacement, newest));
    let third = replacement.expose_handle(newest).unwrap();
    assert_ne!(third, second);
    assert_eq!(
        CageSource::from_owner(&replacement).resolve_wire(second),
        Err(SourceError::Cage(Error::StaleHandle))
    );
    assert_eq!(
        CageSource::from_owner(&replacement).resolve_wire(third),
        Ok(newest)
    );
    // The last representable counter is a fixture, not an issuable caller
    // input. Exhaustion cannot steal an old word or block its release.
    original_storage
        .state
        .acquire(|state| state.wire_last = u64::MAX)
        .unwrap();
    let (exhausted_receipt, exhausted, _) = install(&replacement, None);
    assert_ne!(newest.0.slot(), exhausted.0.slot());
    assert_eq!(newest.0.generation(), exhausted.0.generation());
    assert!(identity(&replacement, newest) != identity(&replacement, exhausted));
    assert_eq!(
        replacement.expose_handle(exhausted),
        Err(Error::IdentityExhausted)
    );
    assert_eq!(replacement.expose_handle(newest), Ok(third));
    CageSource::from_owner(&replacement)
        .release(exhausted, Slow)
        .unwrap();
    replacement.receipts().forget(exhausted_receipt).unwrap();
    CageSource::from_owner(&replacement)
        .release(newest, Slow)
        .unwrap();
    replacement.receipts().forget(receipt).unwrap();
    CageSource::from_owner(&other)
        .release(other_handle, Slow)
        .unwrap();
    other.receipts().forget(other_receipt).unwrap();
}

#[test]
fn grant_admission_rejects_unknown_modes_before_narrowing_the_word() {
    use super::GrantModes;
    for bits in [0, 8, 0x101, u64::MAX] {
        assert_eq!(GrantModes::from_bits(bits), None)
    }
    assert_eq!(GrantModes::from_bits(1), Some(GrantModes::SHARE));
    assert_eq!(GrantModes::from_bits(2), Some(GrantModes::DERIVE));
    assert_eq!(GrantModes::from_bits(4), Some(GrantModes::TRANSFER));
    for bits in 1..=7 {
        assert!(GrantModes::from_bits(bits).is_some())
    }
}
