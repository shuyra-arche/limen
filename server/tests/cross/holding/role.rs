use super::{Action, deliver};
use crate::{
    basis::{
        cage::{CageOwner, CageStorage, CloseProgress, LocalHandle, ObjectProgress},
        pend::{
            PendId, SweepProgress,
            role::{Class, Issuer, Limit, RolePermit},
        },
    },
    cross::holding::{CageSource, HoldingSource},
    utils::{allocator::fund_pend_pool, sync::treaty::TurnMode::Fast},
};
use std::boxed::Box;

fn branch(owner: &CageOwner, handle: LocalHandle) -> PendId {
    HoldingSource::<RolePermit>::from((CageSource::from_owner(owner), handle))
        .discover()
        .unwrap()
        .candidate()
        .pend_id()
}

#[test]
fn sharing_and_transfer_keep_the_branch_while_derivation_can_be_revoked_alone() {
    crate::utils::sync::local::supply::<16>();
    let cage = || Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let (home, first, peer) = (cage(), cage(), cage());
    let source = CageSource::from_owner(&first);
    let other = CageSource::from_owner(&peer);
    let funding = fund_pend_pool::<RolePermit>();
    let records = funding.supply;
    let class = Class::new(0x0501, 1).unwrap();
    let full = Limit::new(class, 7).unwrap();
    let issuer = &*Box::leak(Box::new(Issuer::new(full)));
    let initial = first.reserve_initial(1).unwrap();
    let (target, root) = issuer
        .publish(home.directory(), records, &first, initial, full, Fast)
        .unwrap();
    let handles = first.receipts().initial_result(initial).unwrap().unwrap();
    let original = handles.as_slice()[0];
    first.receipts().forget(initial).unwrap();
    assert_eq!(branch(&first, original), root.pend_id());

    let receive = peer.reserve().unwrap();
    let (shared, revoker) = deliver(
        &target,
        class,
        (source, original),
        &peer,
        receive,
        Action::Share,
        Fast,
    )
    .unwrap();
    assert!(revoker.is_none());
    assert_eq!(peer.receipts().result(receive), Ok(Some(shared)));
    peer.receipts().forget(receive).unwrap();
    assert_eq!(branch(&peer, shared), root.pend_id());

    let receive = first.reserve().unwrap();
    let (moved, revoker) = deliver(
        &target,
        class,
        (other, shared),
        &first,
        receive,
        Action::Transfer,
        Fast,
    )
    .unwrap();
    assert!(revoker.is_none());
    assert_eq!(first.receipts().result(receive), Ok(Some(moved)));
    first.receipts().forget(receive).unwrap();
    assert!(
        HoldingSource::<RolePermit>::from((other, shared))
            .discover()
            .is_err()
    );
    assert_eq!(branch(&first, moved), root.pend_id());

    let derive = |limit| Action::Derive { limit, records };
    let receive = peer.reserve().unwrap();
    let narrow = Limit::new(class, 3).unwrap();
    let (child, revoker) = deliver(
        &target,
        class,
        (source, moved),
        &peer,
        receive,
        derive(narrow),
        Fast,
    )
    .unwrap();
    let child_branch = revoker.unwrap();
    assert_eq!(peer.receipts().result(receive), Ok(Some(child)));
    peer.receipts().forget(receive).unwrap();
    assert_eq!(branch(&peer, child), child_branch.pend_id());
    assert_ne!(root.pend_id(), child_branch.pend_id());

    // The same destination stays reserved through every failed disposition.
    let receive = first.reserve().unwrap();
    let observation = Limit::new(Class::new(0x100b, 32).unwrap(), 1).unwrap();
    for action in [derive(full), derive(observation), Action::Transfer] {
        assert!(
            deliver(
                &target,
                class,
                (other, child),
                &first,
                receive,
                action,
                Fast
            )
            .is_err()
        );
        assert_eq!(first.receipts().result(receive), Ok(None));
        assert_eq!(branch(&peer, child), child_branch.pend_id());
    }
    let (alias, _) = deliver(
        &target,
        class,
        (other, child),
        &first,
        receive,
        Action::Share,
        Fast,
    )
    .unwrap();
    first.receipts().forget(receive).unwrap();
    assert_eq!(branch(&first, alias), child_branch.pend_id());

    let sweep = child_branch.revoke().unwrap();
    let receive = peer.reserve().unwrap();
    for holder in [(source, alias), (other, child)] {
        assert!(deliver(&target, class, holder, &peer, receive, Action::Share, Fast).is_err());
        assert_eq!(peer.receipts().result(receive), Ok(None));
    }
    let (live, _) = deliver(
        &target,
        class,
        (source, original),
        &peer,
        receive,
        Action::Share,
        Fast,
    )
    .unwrap();
    peer.receipts().forget(receive).unwrap();
    assert_eq!(branch(&peer, live), root.pend_id());
    assert!((0..8).any(|_| sweep.advance(Fast).unwrap() == SweepProgress::Settled));

    source.release(alias, Fast).unwrap();
    other.release(child, Fast).unwrap();
    funding.child(child_branch.pend_id()).reclaim(Fast).unwrap();
    source.release(original, Fast).unwrap();
    source.release(moved, Fast).unwrap();
    other.release(live, Fast).unwrap();
    target.revoke(Fast).unwrap();
    assert!((0..16).any(|_| target.advance(Fast).unwrap() == ObjectProgress::Detached));
    let returned = issuer.returned().unwrap().unwrap();
    returned.take().unwrap();
    funding.root(&target, root.pend_id()).reclaim(Fast).unwrap();
    returned.retire(Fast).unwrap();
    funding.finish();
    for owner in [first, peer, home] {
        owner.begin_close().unwrap();
        assert!((0..32).any(|_| owner.advance_close(Fast).unwrap() == CloseProgress::Retired));
    }
}

// Two independently provisioned controllers both use IRQ 10. The number
// belongs to the controller. Only the owner can select the admitted target.
struct Controller {
    irq10: &'static Issuer,
}

impl Controller {
    fn new(limit: Limit) -> Self {
        Self {
            irq10: Box::leak(Box::new(Issuer::new(limit))),
        }
    }
}

#[test]
fn the_real_issuer_role_and_generation_must_all_match() {
    use crate::basis::{
        cage::{Cancel, Published},
        pend::{BranchRevoker, role::Target},
    };
    crate::utils::sync::local::supply::<16>();
    let cage = || Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let (home, driver, peer) = (cage(), cage(), cage());
    let funding = fund_pend_pool::<RolePermit>();
    let records = funding.supply;
    let control = Class::new(0x0501, 1).unwrap();
    let observation = Class::new(0x100b, 32).unwrap();
    let limit = Limit::new(control, Limit::SHARE).unwrap();
    assert!(Limit::new(control, 8).is_none());
    assert!(Class::new(0, 1).is_none());
    assert!(Class::new(0x0501, 0).is_none());
    let a = Controller::new(limit);
    let b = Controller::new(limit);
    let observer = Controller::new(Limit::new(observation, Limit::SHARE).unwrap());
    let first = driver.reserve_initial(1).unwrap();
    let publish = |owner: &Controller, receive, role| {
        owner
            .irq10
            .publish(home.directory(), records, &driver, receive, role, Fast)
    };
    for invalid in [
        Limit::new(control, 7).unwrap(),
        Limit::new(observation, 1).unwrap(),
    ] {
        assert!(publish(&a, first, invalid).is_err());
        assert_eq!(driver.receipts().initial_result(first), Ok(None));
    }
    assert_eq!(driver.receipts().cancel(first), Ok(Cancel::Cancelled));
    assert!(publish(&a, first, limit).is_err());
    driver.receipts().forget(first).unwrap();
    let pair = driver.reserve_initial(2).unwrap();
    assert!(publish(&a, pair, limit).is_err());
    assert_eq!(driver.receipts().initial_result(pair), Ok(None));
    driver.receipts().cancel(pair).unwrap();
    driver.receipts().forget(pair).unwrap();

    let issue = |owner: &Controller, limit| {
        let initial = driver.reserve_initial(1).unwrap();
        let (target, root) = publish(owner, initial, limit).unwrap();
        let installed = driver.receipts().initial_result(initial).unwrap().unwrap();
        driver.receipts().forget(initial).unwrap();
        (target, root, installed.as_slice()[0])
    };
    let (target_a, root_a, handle_a) = issue(&a, limit);
    let duplicate = driver.reserve_initial(1).unwrap();
    assert!(publish(&a, duplicate, limit).is_err());
    assert_eq!(driver.receipts().initial_result(duplicate), Ok(None));
    assert_eq!(branch(&driver, handle_a), root_a.pend_id());
    driver.receipts().cancel(duplicate).unwrap();
    driver.receipts().forget(duplicate).unwrap();
    let (target_b, root_b, handle_b) = issue(&b, limit);
    let (target_observation, observation_root, watch) =
        issue(&observer, Limit::new(observation, 1).unwrap());
    let source = CageSource::from_owner(&driver);
    let receive = peer.reserve().unwrap();
    let share = |target: &Published<Target>, handle| {
        deliver(
            target,
            control,
            (source, handle),
            &peer,
            receive,
            Action::Share,
            Fast,
        )
    };
    for (target, handle) in [
        (&target_a, handle_b),
        (&target_b, handle_a),
        (&target_a, watch),
        (&target_observation, watch),
    ] {
        assert!(share(target, handle).is_err());
        assert_eq!(peer.receipts().result(receive), Ok(None));
    }

    let retire = |owner: &Controller, target: &Published<Target>, root: BranchRevoker, handle| {
        source.release(handle, Fast).unwrap();
        target.revoke(Fast).unwrap();
        assert!((0..16).any(|_| target.advance(Fast).unwrap() == ObjectProgress::Detached));
        let returned = owner.irq10.returned().unwrap().unwrap();
        returned.take().unwrap();
        funding.root(target, root.pend_id()).reclaim(Fast).unwrap();
        returned.retire(Fast).unwrap();
    };
    retire(&a, &target_a, root_a, handle_a);
    let (next, root, new_handle) = issue(&a, limit);
    assert!(share(&target_a, new_handle).is_err());
    assert!(share(&next, handle_a).is_err());
    assert_eq!(peer.receipts().result(receive), Ok(None));
    let (shared, _) = share(&next, new_handle).unwrap();
    assert_eq!(branch(&peer, shared), root.pend_id());
    peer.receipts().forget(receive).unwrap();
    CageSource::from_owner(&peer).release(shared, Fast).unwrap();
    retire(&a, &next, root, new_handle);
    retire(&b, &target_b, root_b, handle_b);
    retire(&observer, &target_observation, observation_root, watch);
    funding.finish();
    for owner in [driver, peer, home] {
        owner.begin_close().unwrap();
        assert!((0..32).any(|_| owner.advance_close(Fast).unwrap() == CloseProgress::Retired));
    }
}
