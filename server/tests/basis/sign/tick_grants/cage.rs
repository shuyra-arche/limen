//! Cage handles keep one exact Tick grant across sharing and transfer.
use core::mem::MaybeUninit;

use limen_server::{
    basis::{
        cage::{CageStorage, CloseProgress, ObjectSlot},
        pend::{HoldingSlot, RootSupply},
        sign::{SignPermit, SignRights, Tick, TickGrants, TickOwner, TickPublication},
    },
    cross::holding::{CageSource, tick::Error},
    metal::sync::treaty::TurnMode::Slow,
};

static CAGE: CageStorage = CageStorage::new();
static SLOT: ObjectSlot<TickOwner<1>> = ObjectSlot::new();
static OTHER_SLOT: ObjectSlot<TickOwner<1>> = ObjectSlot::new();
static ROOT: HoldingSlot<SignPermit> = HoldingSlot::new();
static CHILD: HoldingSlot<SignPermit> = HoldingSlot::new();
static OTHER_ROOT: HoldingSlot<SignPermit> = HoldingSlot::new();
static mut GRANTS: TickGrants<2> = TickGrants::new();
static mut OTHER_GRANTS: TickGrants<1> = TickGrants::new();
static mut TICK: MaybeUninit<Tick<1>> = MaybeUninit::uninit();
static mut OTHER: MaybeUninit<Tick<1>> = MaybeUninit::uninit();

pub(super) fn check() {
    let records = super::wait_material::sign::supply();
    // Each inventory is installed once, before any holder can name its Tick.
    let supply = unsafe { Tick::with_grants(&mut *(&raw mut TICK), &mut *(&raw mut GRANTS)) };
    let tick = supply.source();
    let other_supply =
        unsafe { Tick::with_grants(&mut *(&raw mut OTHER), &mut *(&raw mut OTHER_GRANTS)) };
    let other = other_supply.source();
    let owner = CAGE.create().unwrap();
    let TickPublication {
        object,
        id,
        holding: source,
        revoker: root,
    } = supply
        .create_tick(
            owner.directory(),
            &SLOT,
            SignRights::ALL,
            RootSupply::new(records, &ROOT),
            Slow,
        )
        .unwrap();
    let TickPublication {
        object: other_object,
        id: other_id,
        holding: other_source,
        revoker: other_root,
    } = other_supply
        .create_tick(
            owner.directory(),
            &OTHER_SLOT,
            SignRights::ALL,
            RootSupply::new(records, &OTHER_ROOT),
            Slow,
        )
        .unwrap();
    let cage = CageSource::from_owner(&owner);
    let receipts = owner.receipts();
    let first = owner.reserve().unwrap();
    let handle = tick
        .share_permit_to_cage(source, &owner, first, Slow)
        .unwrap();
    assert_eq!(receipts.result(first), Ok(Some(handle)));
    receipts.forget(first).unwrap();
    source.release().unwrap();

    // The shared holding must keep the Tick open even when the first holder released.
    tick.collect_grants(id, 2).unwrap();
    assert!(other.raise_with_permit((cage, handle), Slow).is_err());
    assert!(!other.lower_with_permit(other_source, Slow).unwrap());
    let second = owner.reserve().unwrap();
    assert!(
        other
            .transfer_permit_to_cage((cage, handle), &owner, second, Slow)
            .is_err()
    );
    assert_eq!(receipts.result(second), Ok(None));

    let (child, role) = tick
        .derive_permit((cage, handle), records, &CHILD, SignRights::RAISE, Slow)
        .unwrap();
    let moved = tick
        .transfer_permit_to_cage((cage, handle), &owner, second, Slow)
        .unwrap();
    assert_eq!(receipts.result(second), Ok(Some(moved)));
    assert!(tick.raise_with_permit((cage, handle), Slow).is_err());
    tick.raise_with_permit(child, Slow).unwrap();
    assert_eq!(tick.lower_with_permit(child, Slow), Err(Error::Rights));
    assert!(tick.lower_with_permit((cage, moved), Slow).unwrap());
    assert!(!tick.lower_with_permit((cage, moved), Slow).unwrap());
    receipts.forget(second).unwrap();
    cage.release(moved, Slow).unwrap();
    tick.collect_grants(id, 2).unwrap();

    // The separate RAISE child survives the ancestor's last Release. Its
    // retained revoker still closes the complete authorization chain.
    tick.raise_with_permit(child, Slow).unwrap();
    root.revoke().unwrap();
    assert!(tick.raise_with_permit(child, Slow).is_err());
    tick.collect_grants(id, 2).unwrap();
    let returned = super::publication::detach(&object, &SLOT);
    returned.take().unwrap().retire().unwrap();
    child.release().unwrap();
    super::derived::discover(records, role.pend_id())
        .reclaim(Slow)
        .unwrap();
    super::publication::root(&object, records, root.pend_id())
        .reclaim(Slow)
        .unwrap();
    returned.retire(Slow).unwrap();
    other_source.release().unwrap();
    other.collect_grants(other_id, 1).unwrap();
    let returned = super::publication::detach(&other_object, &OTHER_SLOT);
    returned.take().unwrap().retire().unwrap();
    super::publication::root(&other_object, records, other_root.pend_id())
        .reclaim(Slow)
        .unwrap();
    returned.retire(Slow).unwrap();

    owner.begin_close().unwrap();
    for _ in 0..16 {
        if owner.advance_close(Slow).unwrap() == CloseProgress::Retired {
            return;
        }
    }
    panic!("original Cage still retained");
}
