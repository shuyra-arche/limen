use std::boxed::Box;

use crate::{
    basis::{
        cage::{CageStorage, CloseProgress, ObjectProgress, ObjectSlot},
        flat::{FlatObjectSlot, FlatPermit, FlatRight, FlatStorage, SlotStorage},
        pend::{self, HoldingSlot, RecordCursor, RecordDiscovery, RootSupply},
    },
    cross::holding::CageSource,
};
use {
    limen_treaty::model::PageOffset,
    metal::model::{PageCount, PageSize},
};

use super::{Error, TurnMode, share_maintenance_to_cage};

#[test]
fn flat_maintenance_delivery_preserves_authority_and_holding_identity() {
    // Deriving from a child adds its own Node to the seven-Turn root path.
    crate::metal::processor::executor::local::supply::<8>();
    let mode = TurnMode::Slow;
    let holdings = Box::leak(Box::new(SlotStorage::<2>::new()));
    let slot = Box::leak(Box::new(FlatStorage::new(holdings).unwrap()));
    let home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let child_slot = Box::leak(Box::new(crate::basis::cage::ObjectSlot::new()));
    let child_object = home
        .directory()
        .publish_cage(Box::leak(Box::new(CageStorage::new())), child_slot, mode)
        .unwrap();
    let position = Box::leak(Box::new(FlatObjectSlot::new()));
    // One fewer executor node must leave the domain and directory reusable.
    let candidate = &*slot;
    let prepaid = &*position;
    std::thread::scope(|scope| {
        let home = &home;
        scope
            .spawn(move || {
                crate::metal::processor::executor::local::supply::<4>();
                assert!(matches!(
                    candidate.publish_in(
                        home.directory(),
                        prepaid,
                        PageCount::new(2),
                        PageSize::new(4096).unwrap(),
                        mode
                    ),
                    Err(crate::basis::flat::Error::Acquire(
                        crate::metal::sync::treaty::TurnAcquireError::Capacity
                    ))
                ));
            })
            .join()
            .unwrap();
    });
    let (flat, issuer, published) = slot
        .publish_in(
            home.directory(),
            position,
            PageCount::new(2),
            PageSize::new(4096).unwrap(),
            mode,
        )
        .unwrap();
    let full = PageOffset::new(0)
        .range(limen_treaty::model::PageCount::new(2))
        .unwrap();
    let narrow = PageOffset::new(0)
        .range(limen_treaty::model::PageCount::new(1))
        .unwrap();
    let flat_funding = crate::metal::memory::allocator::fund_pend_pool::<FlatPermit>();
    let supply = flat_funding.supply;
    let initial = flat_funding.records.capacity().unwrap();
    let root = &*Box::leak(Box::new(HoldingSlot::new()));
    let child = &*Box::leak(Box::new(HoldingSlot::new()));
    let wrong = &*Box::leak(Box::new(HoldingSlot::new()));

    let (held, revoker) = issuer
        .issue(
            &flat,
            RootSupply::new(supply, root),
            full,
            FlatRight::Maintain,
            mode,
        )
        .unwrap();
    let occupied = flat_funding.records.capacity().unwrap();
    assert!(
        issuer
            .issue(
                &flat,
                RootSupply::new(supply, root),
                full,
                FlatRight::Maintain,
                mode,
            )
            .is_err()
    );
    assert_eq!(flat_funding.records.capacity().unwrap(), occupied);
    // An actual root derivation requires seven distinct Turns. Refusal
    // at six must not consume the receiving position or the original pool.
    std::thread::scope(|scope| {
        let issuer = &issuer;
        let flat = &flat;
        scope
            .spawn(move || {
                crate::metal::processor::executor::local::supply::<6>();
                assert!(matches!(
                    issuer.derive_maintenance(flat, held, supply, child, narrow, mode),
                    Err(crate::basis::flat::Error::Acquire(
                        crate::metal::sync::treaty::TurnAcquireError::Capacity
                    ))
                ));
            })
            .join()
            .unwrap();
    });
    assert_eq!(flat_funding.records.capacity().unwrap(), occupied);
    let (derived, child_revoker) = issuer
        .derive_maintenance(&flat, held, supply, child, narrow, mode)
        .unwrap();
    let unused = &*Box::leak(Box::new(HoldingSlot::new()));
    let before = flat_funding.records.capacity().unwrap();
    assert!(matches!(
        issuer.derive_maintenance(&flat, derived, supply, unused, full, mode),
        Err(crate::basis::flat::Error::Scope)
    ));
    assert_eq!(flat_funding.records.capacity().unwrap(), before);
    let (release, release_revoker) = issuer
        .issue(
            &flat,
            RootSupply::new(supply, wrong),
            full,
            FlatRight::Release,
            mode,
        )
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
    let original_root = flat_funding.root(&published, revoker.pend_id());
    assert_eq!(original_root.reclaim(mode), Err(pend::Error::References));
    flat_funding
        .child(child_revoker.pend_id())
        .reclaim(mode)
        .unwrap();
    original_root.reclaim(mode).unwrap();
    flat_funding
        .root(&published, release_revoker.pend_id())
        .reclaim(mode)
        .unwrap();
    assert_eq!(flat_funding.records.capacity().unwrap(), initial);

    published.seal(mode).unwrap();
    assert!(matches!(
        issuer.issue(
            &flat,
            RootSupply::new(supply, root),
            full,
            FlatRight::Maintain,
            mode
        ),
        Err(crate::basis::flat::Error::Pend(
            crate::basis::pend::Error::DistributionClosed
        ))
    ));
    // The other object still issues into its own open Origin.
    let funding = crate::metal::memory::allocator::fund_pend_pool();
    let bind_slot = Box::leak(Box::new(HoldingSlot::new()));
    let (bind, _) = child_object
        .issue_bind(RootSupply::new(funding.supply, bind_slot), mode)
        .unwrap();
    bind.release().unwrap();
    let RecordDiscovery::Found(record) = child_object
        .discover_root(funding.supply, &mut RecordCursor::default(), 64)
        .unwrap()
    else {
        panic!("original Cage root remains discoverable");
    };
    assert_eq!(record.pend_id(), bind.pend_id());
    record.reclaim(mode).unwrap();
    funding.finish();
    home.begin_close().unwrap();
    for _ in 0..32 {
        if home.advance_close(mode).unwrap() == CloseProgress::Retired {
            break;
        }
    }
    let returned = position.returned().unwrap().unwrap();
    let original = returned.take().unwrap();
    returned.retire(mode).unwrap();
    let next = Box::leak(Box::new(ObjectSlot::new()));
    let (original, _) = original
        .publish_in(home.directory(), next, mode)
        .err()
        .unwrap();
    let (binding, next_issuer, publication) = original
        .publish_in(owner.directory(), next, mode)
        .ok()
        .unwrap();
    assert_eq!(binding.id(), flat.id());
    assert!(
        issuer
            .issue(
                &binding,
                RootSupply::new(supply, root),
                full,
                FlatRight::Maintain,
                mode
            )
            .is_err()
    );
    let (renewed, _) = next_issuer
        .issue(
            &binding,
            RootSupply::new(supply, root),
            full,
            FlatRight::Maintain,
            mode,
        )
        .unwrap();
    renewed.release().unwrap();
    flat_funding
        .root(&publication, renewed.pend_id())
        .reclaim(mode)
        .unwrap();
    assert_eq!(flat_funding.records.capacity().unwrap(), initial);
    flat_funding.finish();
    publication.revoke(mode).unwrap();
    assert_eq!(publication.advance(mode).unwrap(), ObjectProgress::Detached);
    let next_return = next.returned().unwrap().unwrap();
    let (original, delete) = next_return.take().unwrap().into_parts();
    next_return.retire(mode).unwrap();
    let child_return = child_slot.returned().unwrap().unwrap();
    assert!(child_return.take().is_ok());
    child_return.retire(mode).unwrap();

    original.begin_delete(delete, mode).unwrap();
    assert_eq!(
        flat.advance_retirement(delete, mode),
        Ok(crate::basis::flat::RetirementProgress::Retired)
    );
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
