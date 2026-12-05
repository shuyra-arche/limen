//! A shared Cell's physical Pend follows the actual native projection.
use super::*;
use limen_server::basis::{
    cage::{ObjectProgress, ObjectSlot},
    cell::{AccessRequest, CellObject, CellPermit},
};

#[path = "../../../../basis/ordinary_ram/allocation.rs"]
mod allocation;

#[inline(never)]
pub(super) unsafe fn check(
    owner: &mut Custody<'_, '_>,
    allowance: &Allowance,
    physical: PhysicalRange,
    mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
    slot: &'static CellSlot,
    address: u64,
    load: &impl Fn(u64) -> u64,
    store: &impl Fn(u64, u64),
) {
    static SPEND: InitialSpend = InitialSpend::for_cells();
    static ALLOCATION: AllocationConstruction = AllocationConstruction::new();
    static HOME: CageStorage = CageStorage::new();
    static OBJECT: ObjectSlot<CellObject> = ObjectSlot::new();
    static RETURN: CellReturn = CellReturn::new();
    static GRANT: DirectSlot<CellPermit> = DirectSlot::new();
    static ACCESS: AccessPreparation = AccessPreparation::new();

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
    let request = AccessRequest::for_admitted(
        owner.context(),
        owner.qualification().id(),
        Rights::READ_WRITE,
    );
    let (grant, _) = object.issue_access(&GRANT, bytes, request, Fast).unwrap();
    let access = ACCESS.prepare(grant, bytes, request, Fast).unwrap();
    let projection = unsafe {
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
        (0..8).any(|_| unsafe { owner.advance_projection(projection, Fast) }.unwrap()
            == ProjectionProgress::Active)
    );
    assert_eq!(load(address), 0);
    store(address, 0x7a);
    assert_eq!(load(address), 0x7a);

    // Releasing the submitting holding cannot drop the accepted physical use.
    grant.release().unwrap();
    assert!(GRANT.reclaim(grant.pend_id(), Fast).is_err());
    owner
        .begin_protect(projection, 1, Rights::READ, None, Fast)
        .unwrap();
    assert!(
        (0..8).any(|_| unsafe { owner.advance_projection(projection, Fast) }.unwrap()
            == ProjectionProgress::Active)
    );
    assert_eq!(load(address), 0x7a);

    // The physical branch itself must discover the exact native Projection;
    // there is no ordinary Unmap request or surviving caller holding.
    object.revoke(Fast).unwrap();
    let mut removing = false;
    for _ in 0..32 {
        match object.advance(Fast).unwrap() {
            ObjectProgress::AwaitUse(sweep) => {
                owner
                    .nest()
                    .advance_revoke(owner.id(), &sweep, Fast)
                    .unwrap();
            }
            ObjectProgress::Pending => {}
            ObjectProgress::Detached => panic!("physical use detached before withdrawal"),
        }
        if owner.nest().observe_projection(projection).unwrap().phase == ProjectionPhase::Removing
        {
            removing = true;
            break;
        }
    }
    assert!(removing);
    assert!(OBJECT.returned().unwrap().is_none());
    assert!(
        (0..8).any(|_| unsafe { owner.advance_projection(projection, Fast) }.unwrap()
            == ProjectionProgress::Removed)
    );
    let mut detached = false;
    for _ in 0..32 {
        match object.advance(Fast).unwrap() {
            ObjectProgress::AwaitUse(sweep) => {
                owner
                    .nest()
                    .advance_revoke(owner.id(), &sweep, Fast)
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
    GRANT.reclaim(grant.pend_id(), Fast).unwrap();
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
    limen_server::metal::platform::boot::treaty::write(
        "PASS shared-projection physical-revoke=1 retained-use=1 narrowed=1 refund=1\n",
    );
}
