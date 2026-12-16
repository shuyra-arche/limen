//! A shared Cell's physical Pend follows the actual native projection.
use super::*;
use limen_server::basis::{
    cage::{ObjectProgress, ObjectSlot},
    cell::{CellObject, CellPermit, UseRequest},
};

#[path = "../../../../basis/ordinary_ram/allocation.rs"]
mod allocation;

#[inline(never)]
pub(super) unsafe fn check(
    owner: &mut Custody<'_, '_>,
    allowance: &Allowance,
    physical: PhysicalRange,
    mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
    slot: &'static CellStorage,
    address: u64,
    load: &impl Fn(u64) -> u64,
    store: &impl Fn(u64, u64),
    supply: &'static PendPool<CellPermit>,
) {
    static SPEND: InitialSpend = InitialSpend::for_cells();
    static ALLOCATION: AllocationConstruction = AllocationConstruction::new();
    static HOME: CageStorage = CageStorage::new();
    static OBJECT: ObjectSlot<CellObject> = ObjectSlot::new();
    static RETURN: CellReturn = CellReturn::new();
    static GRANT: HoldingSlot<CellPermit> = HoldingSlot::new();
    static REPLACEMENT: HoldingSlot<CellPermit> = HoldingSlot::new();
    static ACCESS: UseReceiver = UseReceiver::new();

    let before = allowance.balance().unwrap();
    let (material, spending, closing) =
        unsafe { allocation::allocate(allowance, physical, mapped, &SPEND, &ALLOCATION) };
    let allocation = material.id();
    let private = slot.create_private(spending, material, Fast).ok().unwrap();
    let cell = private.id();
    closing.revoke().unwrap();
    spending.release().unwrap();
    let home = HOME.create().unwrap();
    let object = private
        .publish_in(home.directory(), &OBJECT, &RETURN, Fast)
        .ok()
        .unwrap();

    let bytes = ByteRange::new(ByteOffset::new(0), ByteOffset::new(4096)).unwrap();
    let request =
        UseRequest::for_admitted(owner.deck(), owner.qualification().id(), Rights::READ_WRITE);
    let (grant, _) = object
        .issue_access(RootSupply::new(supply, &GRANT), bytes, request, Fast)
        .unwrap();
    let access = ACCESS.prepare(grant, bytes, request, Fast).unwrap();
    let projected_view = unsafe {
        owner.map(
            nest::Placement::Standalone,
            InternalAddress::new(address),
            &ACCESS,
            access,
            Fast,
        )
    }
    .unwrap();
    assert_eq!(ACCESS.observe(), Ok(None));
    assert!(
        (0..8)
            .any(|_| unsafe { owner.advance_view(projected_view, Fast) }.unwrap()
                == ViewProgress::Active)
    );
    assert_eq!(load(address), 0);
    store(address, 0x7a);
    assert_eq!(load(address), 0x7a);

    // Releasing the submitting holding cannot drop the accepted physical use.
    grant.release().unwrap();
    assert!(
        cell_authority::root(supply, &object, grant.pend_id())
            .reclaim(Fast)
            .is_err()
    );
    owner
        .begin_protect(projected_view, 1, Rights::READ, None, Fast)
        .unwrap();
    assert!(
        (0..8)
            .any(|_| unsafe { owner.advance_view(projected_view, Fast) }.unwrap()
                == ViewProgress::Active)
    );
    assert_eq!(load(address), 0x7a);

    // An independent branch may replace the old read access. The old
    // registration remains until the native replacement is committed.
    let (replacement, _) = object
        .issue_access(RootSupply::new(supply, &REPLACEMENT), bytes, request, Fast)
        .unwrap();
    let next = ACCESS.prepare(replacement, bytes, request, Fast).unwrap();
    assert_eq!(
        owner.begin_protect(
            projected_view,
            2,
            Rights::READ_WRITE,
            Some((&ACCESS, next)),
            Fast
        ),
        Ok(3)
    );
    let protecting = owner.nest().observe_view(projected_view).unwrap();
    assert_eq!(protecting.access, access);
    assert_eq!(protecting.target_access, Some(next));
    assert!(
        cell_authority::root(supply, &object, grant.pend_id())
            .reclaim(Fast)
            .is_err()
    );
    assert!(
        (0..8)
            .any(|_| unsafe { owner.advance_view(projected_view, Fast) }.unwrap()
                == ViewProgress::Active)
    );
    let current = owner.nest().observe_view(projected_view).unwrap();
    assert_eq!(current.revision, 3);
    assert_eq!(current.access, next);
    assert_eq!(current.target_access, None);
    cell_authority::root(supply, &object, grant.pend_id())
        .reclaim(Fast)
        .unwrap();
    store(address, 0x81);
    assert_eq!(load(address), 0x81);

    // A second widening uses the SAME Pend as its retained read revision.
    // Revoking before completion must withdraw both exact registrations.
    assert_eq!(
        owner.begin_protect(projected_view, 3, Rights::READ, None, Fast),
        Ok(4)
    );
    assert!(
        (0..8)
            .any(|_| unsafe { owner.advance_view(projected_view, Fast) }.unwrap()
                == ViewProgress::Active)
    );
    let target = ACCESS.prepare(replacement, bytes, request, Fast).unwrap();
    assert_eq!(
        owner.begin_protect(
            projected_view,
            4,
            Rights::READ_WRITE,
            Some((&ACCESS, target)),
            Fast
        ),
        Ok(5)
    );
    let wave = owner.nest().observe_view(projected_view).unwrap();
    assert_eq!(wave.access, next);
    assert_eq!(wave.target_access, Some(target));
    replacement.release().unwrap();
    assert!(
        cell_authority::root(supply, &object, replacement.pend_id())
            .reclaim(Fast)
            .is_err()
    );

    // The physical branch itself must discover the exact native Projection;
    // there is no ordinary Unmap request or surviving caller holding.
    object.revoke(Fast).unwrap();
    let mut removing = false;
    for _ in 0..32 {
        match object.advance(Fast).unwrap() {
            ObjectProgress::AwaitUse(sweep) => {
                owner
                    .nest()
                    .locate(owner.id())
                    .advance_revoke(&sweep, Fast)
                    .unwrap();
            }
            ObjectProgress::Pending => {}
            ObjectProgress::Detached => panic!("physical use detached before withdrawal"),
        }
        if owner.nest().observe_view(projected_view).unwrap().phase == ViewPhase::Removing {
            removing = true;
            break;
        }
    }
    assert!(removing);
    assert!(OBJECT.returned().unwrap().is_none());
    assert!(
        (0..8)
            .any(|_| unsafe { owner.advance_view(projected_view, Fast) }.unwrap()
                == ViewProgress::Removed)
    );
    let mut detached = false;
    for _ in 0..32 {
        match object.advance(Fast).unwrap() {
            ObjectProgress::AwaitUse(sweep) => {
                owner
                    .nest()
                    .locate(owner.id())
                    .advance_revoke(&sweep, Fast)
                    .unwrap();
            }
            ObjectProgress::Pending => {}
            ObjectProgress::Detached => {
                detached = true;
                break;
            }
        }
    }
    assert!(detached);
    let returned = OBJECT.returned().unwrap().unwrap();
    returned.take().unwrap().release(Fast).ok().unwrap();
    cell_authority::root(supply, &object, replacement.pend_id())
        .reclaim(Fast)
        .unwrap();
    returned.retire(Fast).unwrap();
    let mut retired = None;
    unsafe { RETURN.retire(cell, &mut retired, Fast) }.unwrap();
    let mut receipt = None;
    unsafe { retired.unwrap().begin_return(&mut receipt) }
        .ok()
        .unwrap();
    let receipt = receipt.unwrap();
    let original = receipt.finish(Fast).unwrap();
    assert_eq!(original.allocation, allocation);
    assert_eq!(original.physical, physical);
    receipt.acknowledge().unwrap();
    assert_eq!(allowance.balance(), Ok(before));
    home.begin_close().unwrap();
    assert!((0..16).any(|_| home.advance_close(Fast).unwrap() == CloseProgress::Retired));
    metal::boot::treaty::write(
        "PASS shared-projection physical-revoke=1 retained-use=1 narrowed=1 replaced=1 cancelled=1 refund=1\n",
    );
}
