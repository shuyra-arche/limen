//! Public Sign operations under the controlled Host synchronization fixture.

use crate as limen_server;
use std::boxed::Box;

use crate::{
    basis::{
        cage::{self, CageStorage, CloseProgress, ObjectSlot},
        pend::{self, HoldingSlot, RootSupply},
        sign::{SignPermit, SignRights, Tick, TickGrants, TickPublication},
    },
    cross::holding::{CageSource, tick::Error},
    metal::sync::treaty::TurnMode::Slow,
};

#[path = "tick_grants/capacity.rs"]
mod capacity;
#[path = "tick_grants/derived.rs"]
mod derived;
#[path = "tick_grants/publication.rs"]
mod publication;

#[test]
fn managed_tick_publication_failure_and_reuse_preserve_grants() {
    crate::metal::processor::executor::local::supply::<10>();
    let funding = crate::metal::memory::allocator::fund_pend_pool();
    capacity::check(funding.supply, funding.records);
    funding.finish();
}

#[test]
fn owner_cage_and_managed_tick_share_one_logical_authorization_path() {
    crate::metal::processor::executor::local::supply::<10>();
    let funding = crate::metal::memory::allocator::fund_pend_pool();
    let records = funding.supply;
    let grants = Box::leak(Box::new(TickGrants::<2>::new()));
    let supply = Tick::<1>::with_grants(
        Box::leak(Box::new(core::mem::MaybeUninit::uninit())),
        grants,
    );
    let tick = supply.source();
    let root = &*Box::leak(Box::new(HoldingSlot::<SignPermit>::new()));
    let child = &*Box::leak(Box::new(HoldingSlot::<SignPermit>::new()));
    let storage = &*Box::leak(Box::new(CageStorage::new()));

    let owner = storage.create().unwrap();
    let slot = &*Box::leak(Box::new(ObjectSlot::new()));
    let TickPublication {
        object,
        id,
        holding,
        revoker,
    } = supply
        .create_tick(
            owner.directory(),
            slot,
            SignRights::ALL,
            RootSupply::new(records, root),
            Slow,
        )
        .unwrap();
    // Direct Share and Transfer allocate only a holding contribution. The
    // destination can later receive a separately funded derived record.
    let position = &*Box::leak(Box::new(HoldingSlot::new()));
    let free = funding.records.capacity().unwrap().free;
    let shared = tick.share_permit(holding, position, Slow).unwrap();
    assert_eq!(shared.pend_id(), holding.pend_id());
    assert!(matches!(
        tick.transfer_permit(holding, position, Slow),
        Err(Error::Pend(pend::Error::Installed))
    ));
    let moved = tick.transfer_permit(shared, child, Slow).unwrap();
    assert_eq!(moved.pend_id(), holding.pend_id());
    assert!(tick.raise_with_permit(shared, Slow).is_err());
    assert_eq!(funding.records.capacity().unwrap().free, free);
    moved.release().unwrap();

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
        .derive_permit((cage, handle), records, child, SignRights::RAISE, Slow)
        .unwrap();
    tick.raise_with_permit(derived, Slow).unwrap();
    assert_eq!(tick.lower_with_permit(derived, Slow), Err(Error::Rights));
    assert!(tick.lower_with_permit((cage, handle), Slow).unwrap());
    revoker.revoke().unwrap();
    assert!(tick.raise_with_permit(derived, Slow).is_err());
    cage.release(handle, Slow).unwrap();
    derived.release().unwrap();

    tick.collect_grants(id, 2).unwrap();
    let returned = publication::detach(&object, slot);
    returned.take().unwrap().retire().unwrap();
    derived::discover(records, child_revoker.pend_id())
        .reclaim(Slow)
        .unwrap();
    publication::root(&object, records, revoker.pend_id())
        .reclaim(Slow)
        .unwrap();
    returned.retire(Slow).unwrap();
    funding.finish();

    owner.begin_close().unwrap();
    for _ in 0..16 {
        if owner.advance_close(Slow).unwrap() == CloseProgress::Retired {
            return;
        }
    }
    panic!("original Cage still retained");
}

#[test]
fn shutting_original_cage_returns_tick_while_external_grant_is_still_installed() {
    use crate::basis::{
        pend,
        sign::{GrantError, TickError},
    };
    crate::metal::processor::executor::local::supply::<10>();
    let funding = crate::metal::memory::allocator::fund_pend_pool();
    let records = funding.supply;
    let supply = Tick::<1>::with_grants(
        Box::leak(Box::new(core::mem::MaybeUninit::uninit())),
        Box::leak(Box::new(TickGrants::<2>::new())),
    );
    let tick = supply.source();
    let home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let successor = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let original = &*Box::leak(Box::new(ObjectSlot::new()));
    let replacement = &*Box::leak(Box::new(ObjectSlot::new()));
    let root = &*Box::leak(Box::new(HoldingSlot::new()));
    let child = &*Box::leak(Box::new(HoldingSlot::new()));
    let old = supply
        .create_tick(
            home.directory(),
            original,
            SignRights::ALL,
            RootSupply::new(records, root),
            Slow,
        )
        .unwrap();
    home.begin_close().unwrap();
    tick.raise_with_permit(old.holding, Slow).unwrap();
    assert!(matches!(
        tick.derive_permit(old.holding, records, child, SignRights::ALL, Slow),
        Err(Error::Pend(pend::Error::DistributionClosed))
    ));
    assert_eq!(tick.collect_grants(old.id, 1), Ok(0));
    assert!((0..16).any(|_| home.advance_close(Slow).unwrap() == CloseProgress::Retired));

    assert!(tick.lower_with_permit(old.holding, Slow).is_err());
    let returned = original.returned().unwrap().unwrap();
    let custody = returned.take().unwrap();
    assert_eq!(custody.retire(), Err(GrantError::Tick(TickError::State)));
    assert_eq!(tick.collect_grants(old.id, 1), Ok(1));
    custody.retire().unwrap();
    assert_eq!(
        returned.retire(Slow),
        Err(cage::Error::Pend(pend::Error::References))
    );
    let fresh = supply
        .create_tick(
            successor.directory(),
            replacement,
            SignRights::ALL,
            RootSupply::new(records, child),
            Slow,
        )
        .unwrap();
    assert_ne!(old.id, fresh.id);
    assert_eq!(custody.retire(), Err(GrantError::Tick(TickError::Gone)));
    old.holding.release().unwrap();
    publication::root(&old.object, records, old.revoker.pend_id())
        .reclaim(Slow)
        .unwrap();
    returned.retire(Slow).unwrap();
    assert_eq!(tick.lower_with_permit(fresh.holding, Slow), Ok(false));
    fresh.holding.release().unwrap();
    publication::root(&fresh.object, records, fresh.revoker.pend_id())
        .reclaim(Slow)
        .unwrap();
    assert_eq!(tick.collect_grants(fresh.id, 1), Ok(1));
    let returned = publication::detach(&fresh.object, replacement);
    returned.take().unwrap().retire().unwrap();
    returned.retire(Slow).unwrap();
    funding.finish();
}
