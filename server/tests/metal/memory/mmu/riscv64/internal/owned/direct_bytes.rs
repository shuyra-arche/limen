//! One shared ordinary RAM Cell accessed by its actual CPU consumer before paging.
use super::*;
use limen_server::basis::{
    cage::{ObjectProgress, ObjectSlot},
    material::{
        CellObject, CellPermit, CellReturn, Error, Rights, derive_access,
        direct::{ByteRequest, ControlOwner, Operation, Outcome, Permit},
        grip,
    },
};
use metal::model::ByteOffset;

#[path = "../../../../../../basis/ordinary_ram/allocation.rs"]
mod allocation;

#[inline(never)]
pub(super) fn check(
    tree: &Tree<'_>,
    supply: &'static PendPool<CellPermit>,
    controls: &'static PendPool<Permit>,
) {
    static RETURN: CellReturn = CellReturn::new();
    static ALLOCATION: AllocationConstruction = AllocationConstruction::new();
    static SPEND: InitialSpend = InitialSpend::for_cells();
    static HOME: CageStorage = CageStorage::new();
    static OBJECT: ObjectSlot<CellObject> = ObjectSlot::new();
    static PHYSICAL: HoldingSlot<CellPermit> = HoldingSlot::new();
    static WRONG_PHYSICAL: HoldingSlot<CellPermit> = HoldingSlot::new();
    static OTHER_PHYSICAL: HoldingSlot<CellPermit> = HoldingSlot::new();
    static DERIVED: HoldingSlot<CellPermit> = HoldingSlot::new();
    static PREPARATION: grip::Palm = grip::Palm::new();
    static OWNER: ByteRequest = ByteRequest::new();
    static WRONG: ByteRequest = ByteRequest::new();
    static CLOSING: ByteRequest = ByteRequest::new();
    static CONTROL: HoldingSlot<Permit> = HoldingSlot::new();
    static NEXT: HoldingSlot<Permit> = HoldingSlot::new();
    static LAST: HoldingSlot<Permit> = HoldingSlot::new();
    static CLOSING_CONTROL: HoldingSlot<Permit> = HoldingSlot::new();
    static mut ACCESSES: grip::Pool<1> = grip::Pool::new();
    static mut SLOT: MaybeUninit<CellStorage> = MaybeUninit::uninit();

    let before = tree.allowance.balance().unwrap();
    let end = BASE + PAGES as u64 * PAGE;
    assert_eq!(Context::current(), Some(Context::BARE));
    let slot = unsafe {
        (&mut *(&raw mut SLOT)).write(CellStorage::for_general(&mut *(&raw mut ACCESSES)).unwrap())
    };
    let (material, spending, closing) = unsafe {
        allocation::allocate(
            tree.allowance,
            extent(end - PAGE, end),
            mapped,
            &SPEND,
            &ALLOCATION,
        )
    };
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
    assert_eq!(RETURN.reservation(), Ok(Some(cell)));
    assert_eq!(RETURN.observe(), Ok(None));

    let byte = ByteOffset::new(11).range(ByteLength::new(1)).unwrap();
    let other_byte = ByteOffset::new(12).range(ByteLength::new(1)).unwrap();
    let request = grip::Spec::for_direct_bytes(&OWNER, Rights::READ_WRITE);
    let (physical, _) = object
        .issue_access(RootSupply::new(supply, &PHYSICAL), byte, request, Fast)
        .unwrap();
    let (wrong, _) = object
        .issue_access(
            RootSupply::new(supply, &WRONG_PHYSICAL),
            byte,
            grip::Spec::for_direct_bytes(&WRONG, Rights::READ_WRITE),
            Fast,
        )
        .unwrap();
    let (other, _) = object
        .issue_access(
            RootSupply::new(supply, &OTHER_PHYSICAL),
            byte,
            grip::Spec::for_direct_bytes(&CLOSING, Rights::READ_WRITE),
            Fast,
        )
        .unwrap();
    static CONTROL_OBJECT: ObjectSlot<ControlOwner> = ObjectSlot::new();
    static CLOSING_OBJECT: ObjectSlot<ControlOwner> = ObjectSlot::new();
    let control = unsafe { OWNER.publish_in(home.directory(), &CONTROL_OBJECT, Fast) }.unwrap();
    let closing_control =
        unsafe { CLOSING.publish_in(home.directory(), &CLOSING_OBJECT, Fast) }.unwrap();
    let (permit, revoke) = control
        .issue(RootSupply::new(controls, &CONTROL), Fast)
        .unwrap();
    let (closing, _) = closing_control
        .issue(RootSupply::new(controls, &CLOSING_CONTROL), Fast)
        .unwrap();

    assert_eq!(
        OWNER.submit(wrong, byte, permit, Operation::Write(12), Fast),
        Err(Error::Scope)
    );
    assert_eq!(
        OWNER.submit(physical, other_byte, permit, Operation::Read, Fast),
        Err(Error::Scope)
    );
    wrong.release().unwrap();
    cell_access::root(supply, &object, wrong.pend_id())
        .reclaim(Fast)
        .unwrap();
    assert!(matches!(
        derive_access(physical, supply, &DERIVED, other_byte, request, Fast),
        Err(Error::Scope)
    ));
    assert!(matches!(
        derive_access(
            physical,
            supply,
            &DERIVED,
            byte,
            grip::Spec::for_direct_bytes(&WRONG, Rights::READ),
            Fast
        ),
        Err(Error::Scope)
    ));
    assert!(matches!(
        derive_access(
            physical,
            supply,
            &DERIVED,
            byte,
            grip::Spec::for_direct_bytes(&OWNER, Rights::READ_EXECUTE),
            Fast
        ),
        Err(Error::Scope)
    ));
    let (derived, _) = derive_access(
        physical,
        supply,
        &DERIVED,
        byte,
        grip::Spec::for_direct_bytes(&OWNER, Rights::READ),
        Fast,
    )
    .unwrap();
    assert_eq!(
        OWNER.submit(derived, byte, permit, Operation::Write(12), Fast),
        Err(Error::Scope)
    );

    let write = OWNER
        .submit(physical, byte, permit, Operation::Write(0x6e), Fast)
        .unwrap();
    assert_eq!(
        CLOSING.submit(other, byte, closing, Operation::Read, Fast),
        Err(Error::Occupied)
    );
    assert_eq!(OWNER.forget(write), Err(Error::Scope));
    assert_eq!(OWNER.advance(write, Fast), Ok(Outcome::Written));
    assert_eq!(OWNER.advance(write, Fast), Ok(Outcome::Written));
    OWNER.forget(write).unwrap();

    let read_request = grip::Spec::for_direct_bytes(&OWNER, Rights::READ);
    assert_eq!(
        PREPARATION.prepare(derived, byte, request, Fast),
        Err(Error::Scope)
    );
    let read = PREPARATION
        .prepare(derived, byte, read_request, Fast)
        .unwrap();
    // A rejected consumer leaves the same Grip available to its owner.
    assert_eq!(
        OWNER.submit_prepared(&PREPARATION, read, permit, Operation::Write(0), Fast),
        Err(Error::Access)
    );
    assert_eq!(PREPARATION.observe(), Ok(Some(read)));
    OWNER
        .submit_prepared(&PREPARATION, read, permit, Operation::Read, Fast)
        .unwrap();
    assert_eq!(PREPARATION.observe(), Ok(None));
    assert_eq!(PREPARATION.cancel(read, Fast), Err(Error::Scope));
    assert_eq!(
        OWNER.submit_prepared(&PREPARATION, read, permit, Operation::Read, Fast),
        Err(Error::Scope)
    );
    assert_eq!(OWNER.advance(write, Fast), Err(Error::Scope));
    assert_eq!(OWNER.advance(read, Fast), Ok(Outcome::Read(0x6e)));
    assert_eq!(OWNER.forget(write), Err(Error::Scope));
    assert_eq!(OWNER.advance(read, Fast), Ok(Outcome::Read(0x6e)));
    OWNER.forget(read).unwrap();
    let stale = PREPARATION
        .prepare(derived, byte, read_request, Fast)
        .unwrap();
    // Even the same source, Palm and byte now belong to another generation.
    assert_ne!(read, stale);
    assert_eq!(
        OWNER.submit_prepared(&PREPARATION, read, permit, Operation::Read, Fast),
        Err(Error::Scope)
    );
    assert_eq!(PREPARATION.cancel(read, Fast), Err(Error::Scope));
    assert_eq!(PREPARATION.observe(), Ok(Some(stale)));
    derived.release().unwrap();
    cell_access::child(supply, derived.pend_id())
        .reclaim(Fast)
        .unwrap();
    assert!(
        OWNER
            .submit_prepared(&PREPARATION, stale, permit, Operation::Read, Fast)
            .is_err()
    );
    assert_eq!(PREPARATION.observe(), Ok(Some(stale)));
    PREPARATION.cancel(stale, Fast).unwrap();

    let close_write = CLOSING
        .submit(other, byte, closing, Operation::Write(0xee), Fast)
        .unwrap();
    CLOSING.shut().unwrap();
    assert_eq!(CLOSING.advance(close_write, Fast), Ok(Outcome::Cancelled));
    assert_eq!(CLOSING.advance(close_write, Fast), Ok(Outcome::Cancelled));
    CLOSING.forget(close_write).unwrap();
    closing.release().unwrap();
    other.release().unwrap();
    cell_access::root(supply, &object, other.pend_id())
        .reclaim(Fast)
        .unwrap();

    let cancelled = OWNER
        .submit(physical, byte, permit, Operation::Write(0x99), Fast)
        .unwrap();
    permit.release().unwrap();
    let sweep = revoke.revoke().unwrap();
    for _ in 0..32 {
        if OWNER.advance_revocation(&sweep, Fast).unwrap() {
            break;
        }
    }
    assert!(OWNER.advance_revocation(&sweep, Fast).unwrap());
    assert_eq!(OWNER.advance(cancelled, Fast), Ok(Outcome::Cancelled));
    OWNER.forget(cancelled).unwrap();

    let (next, _) = control
        .issue(RootSupply::new(controls, &NEXT), Fast)
        .unwrap();
    let accepted = PREPARATION
        .prepare(physical, byte, read_request, Fast)
        .unwrap();
    OWNER
        .submit_prepared(&PREPARATION, accepted, next, Operation::Read, Fast)
        .unwrap();
    next.release().unwrap();
    physical.release().unwrap();
    assert_eq!(OWNER.advance(accepted, Fast), Ok(Outcome::Read(0x6e)));
    OWNER.forget(accepted).unwrap();
    cell_access::root(supply, &object, physical.pend_id())
        .reclaim(Fast)
        .unwrap();

    let (physical, _) = object
        .issue_access(RootSupply::new(supply, &PHYSICAL), byte, request, Fast)
        .unwrap();
    object.seal(Fast).unwrap();
    assert!(matches!(
        derive_access(physical, supply, &DERIVED, byte, request, Fast),
        Err(Error::Pend(pend::Error::DistributionClosed))
    ));
    assert!(matches!(
        object.issue_access(
            RootSupply::new(supply, &WRONG_PHYSICAL),
            byte,
            request,
            Fast
        ),
        Err(Error::Pend(pend::Error::DistributionClosed))
    ));
    let (last, _) = control
        .issue(RootSupply::new(controls, &LAST), Fast)
        .unwrap();
    let pending = PREPARATION.prepare(physical, byte, request, Fast).unwrap();
    OWNER
        .submit_prepared(&PREPARATION, pending, last, Operation::Write(0x44), Fast)
        .unwrap();
    object.revoke(Fast).unwrap();
    let mut detached = false;
    for _ in 0..64 {
        match object.advance(Fast).unwrap() {
            ObjectProgress::AwaitUse(sweep) => {
                OWNER.advance_revocation(&sweep, Fast).unwrap();
            }
            ObjectProgress::Pending => {}
            ObjectProgress::Detached => {
                detached = true;
                break;
            }
        }
    }
    assert!(detached);
    assert_eq!(OWNER.advance(pending, Fast), Ok(Outcome::Cancelled));
    OWNER.forget(pending).unwrap();
    last.release().unwrap();

    // The actual Cell can be returned and retired while the old invalid
    // shared holding still occupies its authorization record.
    let returned = OBJECT.returned().unwrap().unwrap();
    let original = returned.take().unwrap();
    assert_eq!(original.id(), cell);
    assert_eq!(RETURN.observe(), Ok(None));
    assert_eq!(RETURN.reservation(), Ok(Some(cell)));
    original.release(Fast).ok().unwrap();
    assert_eq!(RETURN.reservation(), Ok(None));
    assert_eq!(RETURN.observe(), Ok(Some(cell)));
    let mut material = None;
    unsafe { RETURN.retire(cell, &mut material, Fast) }.unwrap();
    assert_eq!(RETURN.observe(), Ok(None));
    let mut receipt = None;
    unsafe { material.unwrap().begin_return(&mut receipt) }
        .ok()
        .unwrap();
    let receipt = receipt.unwrap();
    assert_eq!(receipt.finish(Fast).unwrap().allocation, allocation);
    receipt.acknowledge().unwrap();
    assert_eq!(tree.allowance.balance(), Ok(before));
    assert!(returned.retire(Fast).is_err());
    physical.release().unwrap();
    cell_access::root(supply, &object, physical.pend_id())
        .reclaim(Fast)
        .unwrap();
    returned.retire(Fast).unwrap();
    OWNER.shut().unwrap();
    direct_control::finish(
        control,
        &CONTROL_OBJECT,
        controls,
        &[permit.pend_id(), next.pend_id(), last.pend_id()],
    );
    direct_control::finish(
        closing_control,
        &CLOSING_OBJECT,
        controls,
        &[closing.pend_id()],
    );
    home.begin_close().unwrap();
    for _ in 0..16 {
        if home.advance_close(Fast).unwrap() == CloseProgress::Retired {
            break;
        }
    }
    metal::boot::treaty::write(
        "PASS bare-direct-byte read=1 write=1 revoke=1 consumer-close=1 cell-close=1 caller-exit=1 original-refund=1\n",
    );
}
