//! Public Sign operations under the controlled Host synchronization fixture.

use crate as limen_server;
use std::boxed::Box;

use crate::{
    basis::{
        cage::{self, CageStorage, CloseProgress},
        pend::DirectSlot,
        sign::{SignPermit, SignRights, Tick, TickGrants},
    },
    cross::{cage::CageSource, sign::Error},
    metal::sync::treaty::TurnMode::Slow,
};

#[path = "tick_grants/capacity.rs"]
mod capacity;

#[test]
fn managed_tick_publication_failure_and_reuse_preserve_grants() {
    capacity::check();
}

#[test]
fn owner_cage_and_managed_tick_share_one_logical_authorization_path() {
    let grants = Box::leak(Box::new(TickGrants::<2>::new()));
    let tick = &*Box::leak(Box::new(Tick::<1, ()>::with_grants(grants)));
    let root = &*Box::leak(Box::new(DirectSlot::<SignPermit>::new()));
    let child = &*Box::leak(Box::new(DirectSlot::<SignPermit>::new()));
    let storage = &*Box::leak(Box::new(CageStorage::new()));

    let (id, holding, revoker) = tick.create_tick(SignRights::ALL, root, Slow).unwrap();
    let owner = storage.create().unwrap();
    let cage = CageSource::from_owner(&owner);
    let initial = owner.reserve_initial(1).unwrap();
    assert_eq!(
        tick.transfer_permit_to_cage(holding, &owner, initial.into(), Slow),
        Err(Error::Cage(cage::Error::TypeMismatch))
    );
    assert_eq!(owner.receipts().initial_result(initial), Ok(None));
    owner.receipts().cancel(initial).unwrap();
    owner.receipts().forget(initial).unwrap();
    let receive = owner.reserve().unwrap();
    let handle = tick
        .share_permit_to_cage(holding, &owner, receive, Slow)
        .unwrap();
    assert_eq!(owner.receipts().result(receive), Ok(Some(handle)));
    owner.receipts().forget(receive).unwrap();
    holding.release().unwrap();

    let (derived, child_revoker) = tick
        .derive_permit((cage, handle), child, SignRights::RAISE, Slow)
        .unwrap();
    tick.raise_with_permit(derived, Slow).unwrap();
    assert_eq!(tick.lower_with_permit(derived, Slow), Err(Error::Rights));
    assert!(tick.lower_with_permit((cage, handle), Slow).unwrap());
    revoker.revoke().unwrap();
    assert!(tick.raise_with_permit(derived, Slow).is_err());
    cage.release(handle, Slow).unwrap();
    derived.release().unwrap();

    tick.collect_grants(id, 2).unwrap();
    tick.retire_tick(id).unwrap();
    child.reclaim(child_revoker.branch_id(), Slow).unwrap();
    root.reclaim(revoker.branch_id(), Slow).unwrap();

    owner.begin_close().unwrap();
    for _ in 0..16 {
        if owner.advance_close(Slow).unwrap() == CloseProgress::Retired {
            return;
        }
    }
    panic!("original Cage still retained");
}
