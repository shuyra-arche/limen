use std::boxed::Box;

use crate::{
    basis::{
        cage::{CageStorage, CloseProgress},
        flat::{FlatRetirement, FlatRight, FlatSlot, HoldingStorage},
        pend::DirectSlot,
    },
    cross::cage::CageSource,
};
use limen_treaty::model::{PageCount, PageOffset, PageSize};

use super::{Error, TurnMode, share_maintenance_to_cage};

#[test]
fn flat_maintenance_delivery_preserves_authority_and_holding_identity() {
    let mode = TurnMode::Slow;
    let holdings = Box::leak(Box::new(HoldingStorage::<2>::new()));
    let slot = Box::leak(Box::new(FlatSlot::new(holdings).unwrap()));
    let retirement = Box::leak(Box::new(FlatRetirement::new()));
    let (flat, issuer, delete) = slot
        .publish(
            PageCount::new(2),
            PageSize::new(4096).unwrap(),
            retirement,
            mode,
        )
        .unwrap();
    let full = PageOffset::new(0).range(PageCount::new(2)).unwrap();
    let narrow = PageOffset::new(0).range(PageCount::new(1)).unwrap();
    let root = Box::leak(Box::new(DirectSlot::new()));
    let child = Box::leak(Box::new(DirectSlot::new()));
    let wrong = Box::leak(Box::new(DirectSlot::new()));

    let (held, revoker) = issuer
        .issue(&flat, root, full, FlatRight::Maintain, mode)
        .unwrap();
    let (derived, child_revoker) = issuer
        .derive_maintenance(&flat, held, child, narrow, mode)
        .unwrap();
    let (release, release_revoker) = issuer
        .issue(&flat, wrong, full, FlatRight::Release, mode)
        .unwrap();
    let storage = Box::leak(Box::new(CageStorage::new()));
    let owner = storage.create().unwrap();
    let cage = CageSource::from_owner(&owner);
    let receipts = owner.receipts();
    let receive = owner.reserve().unwrap();
    assert_eq!(
        share_maintenance_to_cage(&issuer, &flat, release, &owner, receive, mode),
        Err(Error::Flat(crate::basis::flat::Error::Scope))
    );
    assert_eq!(receipts.result(receive), Ok(None));
    let handle = share_maintenance_to_cage(&issuer, &flat, derived, &owner, receive, mode).unwrap();
    assert_eq!(receipts.result(receive), Ok(Some(handle)));
    receipts.forget(receive).unwrap();
    derived.release().unwrap();

    let second = owner.reserve().unwrap();
    revoker.revoke().unwrap();
    assert!(
        share_maintenance_to_cage(&issuer, &flat, (cage, handle), &owner, second, mode).is_err()
    );
    assert_eq!(receipts.result(second), Ok(None));
    receipts.cancel(second).unwrap();
    receipts.forget(second).unwrap();
    cage.release(handle, mode).unwrap();
    held.release().unwrap();
    release.release().unwrap();
    child.reclaim(child_revoker.branch_id(), mode).unwrap();
    root.reclaim(revoker.branch_id(), mode).unwrap();
    wrong.reclaim(release_revoker.branch_id(), mode).unwrap();

    flat.begin_delete(delete, mode).unwrap();
    assert_eq!(flat.advance_retirement(delete, mode), Ok(None));
    delete
        .acknowledge(delete.receipt().unwrap().unwrap(), mode)
        .unwrap();

    owner.begin_close().unwrap();
    for _ in 0..16 {
        if owner.advance_close(mode).unwrap() == CloseProgress::Retired {
            return;
        }
    }
    panic!("Cage still retains an obligation");
}
