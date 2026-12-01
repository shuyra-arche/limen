//! One ordinary RAM Cell accessed by its actual CPU consumer before paging.
use super::*;
use limen_server::basis::cell::{
    AccessDiscovery, AccessPreparation, AccessRequest, AccessStorage, CellConstruction, Error,
    Rights,
    direct::{ByteRequest, Operation, Outcome, Permit},
};
use limen_treaty::model::ByteOffset;

#[inline(never)]
pub(super) fn check(tree: &Tree<'_>) {
    static DATA: CellConstruction = CellConstruction::new();
    static ALLOCATION: AllocationConstruction = AllocationConstruction::new();
    static SPEND: InitialSpend = InitialSpend::for_cells();
    static INPUT: AccessPreparation = AccessPreparation::new();
    static OTHER: AccessPreparation = AccessPreparation::new();
    static OWNER: ByteRequest = ByteRequest::new();
    static WRONG: ByteRequest = ByteRequest::new();
    static CONTROL: DirectSlot<Permit> = DirectSlot::new();
    static NEXT: DirectSlot<Permit> = DirectSlot::new();
    static mut ACCESSES: AccessStorage<1> = AccessStorage::new();
    static mut SLOT: MaybeUninit<CellSlot> = MaybeUninit::uninit();
    let before = tree.allowance.balance().unwrap();
    let end = BASE + PAGES as u64 * PAGE;
    assert_eq!(Context::current(), Some(Context::BARE));
    let slot = unsafe {
        (&mut *(&raw mut SLOT)).write(CellSlot::for_cells(&mut *(&raw mut ACCESSES)).unwrap())
    };
    let (cell, allocation) = unsafe {
        mapping::publish_data(
            tree.allowance,
            extent(end - PAGE, end),
            mapped,
            slot,
            &SPEND,
            &ALLOCATION,
            &DATA,
        )
    };
    let byte = ByteOffset::new(11).range(ByteLength::new(1)).unwrap();
    let grant = AccessRequest::for_direct_bytes(&OWNER, Rights::READ_WRITE);
    let prepare = || DATA.prepare(cell, byte, grant, &INPUT, Fast).unwrap();
    let (permit, revoke) = unsafe { OWNER.issue(&CONTROL, Fast) }.unwrap();
    let wrong = DATA
        .prepare(
            cell,
            byte,
            AccessRequest::for_direct_bytes(&WRONG, Rights::READ_WRITE),
            &INPUT,
            Fast,
        )
        .unwrap();
    assert_eq!(
        OWNER.submit(&INPUT, wrong, permit, Operation::Write(12), Fast),
        Err(Error::Scope)
    );
    INPUT.cancel(wrong, Fast).unwrap();
    let write = prepare();
    assert_eq!(
        DATA.prepare(cell, byte, grant, &OTHER, Fast),
        Err(Error::Capacity)
    );
    OWNER
        .submit(&INPUT, write, permit, Operation::Write(0x6e), Fast)
        .unwrap();
    assert_eq!(
        DATA.prepare(cell, byte, grant, &OTHER, Fast),
        Err(Error::Occupied)
    );
    assert_eq!(OWNER.advance(write, Fast), Ok(Outcome::Written));
    assert_eq!(OWNER.advance(write, Fast), Ok(Outcome::Written));
    OWNER.forget(write).unwrap();
    let read = prepare();
    OWNER
        .submit(&INPUT, read, permit, Operation::Read, Fast)
        .unwrap();
    assert_eq!(OWNER.advance(write, Fast), Err(Error::Scope));
    assert_eq!(OWNER.advance(read, Fast), Ok(Outcome::Read(0x6e)));
    OWNER.forget(read).unwrap();
    // Close a different consumer after it has accepted a real write. Repeated
    // settlement must preserve cancellation and leave the original byte intact.
    static CLOSING: ByteRequest = ByteRequest::new();
    static CLOSING_CONTROL: DirectSlot<Permit> = DirectSlot::new();
    let (closing, _) = unsafe { CLOSING.issue(&CLOSING_CONTROL, Fast) }.unwrap();
    let close_write = DATA
        .prepare(
            cell,
            byte,
            AccessRequest::for_direct_bytes(&CLOSING, Rights::READ_WRITE),
            &INPUT,
            Fast,
        )
        .unwrap();
    CLOSING
        .submit(&INPUT, close_write, closing, Operation::Write(0xee), Fast)
        .unwrap();
    CLOSING.shut().unwrap();
    assert_eq!(CLOSING.advance(close_write, Fast), Ok(Outcome::Cancelled));
    assert_eq!(CLOSING.advance(close_write, Fast), Ok(Outcome::Cancelled));
    CLOSING.forget(close_write).unwrap();
    closing.release().unwrap();
    let cancelled = prepare();
    OWNER
        .submit(&INPUT, cancelled, permit, Operation::Write(0x99), Fast)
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
    let (next, _) = unsafe { OWNER.issue(&NEXT, Fast) }.unwrap();
    let accepted = prepare();
    OWNER
        .submit(&INPUT, accepted, next, Operation::Read, Fast)
        .unwrap();
    next.release().unwrap();
    assert_eq!(OWNER.advance(accepted, Fast), Ok(Outcome::Read(0x6e)));
    OWNER.forget(accepted).unwrap();
    static LAST: DirectSlot<Permit> = DirectSlot::new();
    let (last, _) = unsafe { OWNER.issue(&LAST, Fast) }.unwrap();
    let pending = prepare();
    OWNER
        .submit(&INPUT, pending, last, Operation::Read, Fast)
        .unwrap();
    DATA.shut(cell, Fast).unwrap();
    DATA.release(cell).unwrap();
    let mut material = None;
    assert!(unsafe { DATA.retire(cell, &mut material, Fast) }.is_err());
    let mut cursor = DATA.closed_accesses(cell).unwrap();
    let AccessDiscovery::Accepted { consumer, access } = cursor.advance(Fast).unwrap() else {
        panic!("original direct use")
    };
    OWNER
        .accept_closed_access(&mut cursor, consumer, access, Fast)
        .unwrap();
    assert_eq!(OWNER.advance(pending, Fast), Ok(Outcome::Cancelled));
    assert_eq!(cursor.advance(Fast), Ok(AccessDiscovery::End));
    OWNER.shut().unwrap();
    last.release().unwrap();
    unsafe { DATA.retire(cell, &mut material, Fast) }.unwrap();
    let mut receipt = None;
    unsafe { material.unwrap().begin_return(&mut receipt) }
        .ok()
        .unwrap();
    let receipt = receipt.unwrap();
    assert_eq!(receipt.finish(Fast).unwrap().allocation, allocation);
    receipt.acknowledge().unwrap();
    assert_eq!(tree.allowance.balance(), Ok(before));
    limen_server::metal::platform::boot::treaty::write(
        "PASS bare-direct-byte read=1 write=1 revoke=1 consumer-close=1 cell-close=1 caller-exit=1 original-refund=1\n",
    );
}
