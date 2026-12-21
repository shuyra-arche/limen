//! Shared physical authority for a real CPU and device projection.
use super::*;
use core::sync::atomic::Ordering;
use limen_server::basis::{
    cage::{ObjectProgress, ObjectSlot},
    material::{CellObject, CellPermit, CellReturn},
};

#[path = "../../../../../../basis/ordinary_ram/allocation.rs"]
mod allocation;

#[inline(never)]
pub(super) fn check(
    owner: &mut Custody<'_, '_>,
    native: &mut external::Custody,
    tree: &Tree<'_>,
    slot: &'static CellStorage,
    range: PhysicalRange,
    source: &'static external::RequesterSlot,
    admin: pend::HoldingAccess<mapping::DeckPermit>,
    pte: *const u64,
    supply: &'static PendPool<CellPermit>,
) {
    static SPEND: InitialSpend = InitialSpend::for_cells();
    static ALLOCATION: AllocationConstruction = AllocationConstruction::new();
    static HOME: CageStorage = CageStorage::new();
    static OBJECT: ObjectSlot<CellObject> = ObjectSlot::new();
    static RETURN: CellReturn = CellReturn::new();
    static CPU: HoldingSlot<CellPermit> = HoldingSlot::new();
    static DEVICE: HoldingSlot<CellPermit> = HoldingSlot::new();
    static CPU_ACCESS: grip::Palm = grip::Palm::new();
    static DEVICE_ACCESS: grip::Palm = grip::Palm::new();

    let before = tree.allowance.balance().unwrap();
    let (material, spending, closing) =
        unsafe { allocation::allocate(tree.allowance, range, mapped, &SPEND, &ALLOCATION) };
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
    let bytes = ByteRange::new(ByteOffset::new(PAGE), ByteOffset::new(2 * PAGE)).unwrap();
    let request =
        grip::Spec::for_admitted(owner.deck(), owner.qualification().id(), Rights::READ_WRITE);
    let (cpu, _) = object
        .issue_access(RootSupply::new(supply, &CPU), bytes, request, Fast)
        .unwrap();
    let access = CPU_ACCESS.prepare(cpu, bytes, request, Fast).unwrap();
    let inline = unsafe {
        owner.map(
            None,
            InternalAddress::new(ADDRESS),
            &CPU_ACCESS,
            access,
            Fast,
        )
    }
    .unwrap();
    assert_eq!(
        unsafe { owner.advance_view(inline, Fast) },
        Ok(ViewProgress::Active)
    );
    let deck = native.deck();
    let request = grip::Spec::for_pier(deck, source.id(), Rights::READ);
    let (physical, revoke) = object
        .issue_access(RootSupply::new(supply, &DEVICE), bytes, request, Fast)
        .unwrap();
    let access = DEVICE_ACCESS
        .prepare(physical, bytes, request, Fast)
        .unwrap();
    let projected_view = native
        .project(
            inline.memo(),
            deck,
            admin,
            source,
            &DEVICE_ACCESS,
            access,
            Fast,
        )
        .unwrap();
    let duty = native
        .prepay_requester_exclusion(projected_view, source)
        .unwrap();
    let binding = arm(native, projected_view, admin, source);
    unsafe { (ADDRESS as *mut u32).write_volatile(0x19ba_4f20) };
    physical.release().unwrap();
    assert!(
        cell_access::root(supply, &object, physical.pend_id())
            .reclaim(Fast)
            .is_err()
    );
    device::HOLD_DRAIN.store(true, Ordering::Release);
    unsafe {
        guest::command::submit::<device::Traffic>(
            native,
            binding,
            source,
            ByteLength::new(4),
            Direction::ReadMemory,
            external::RequesterMembers::Primary,
            Fast,
        )
    }
    .unwrap();
    assert_eq!(
        source.observe_pair(binding).map(|view| view.pending),
        Ok([true, false])
    );

    let sweep = revoke.revoke().unwrap();
    for _ in 0..16 {
        owner
            .nest()
            .locate(owner.id())
            .advance_revoke(&sweep, Fast)
            .unwrap();
        if owner.nest().observe_view(projected_view).unwrap().phase()
            == mapping::ViewPhase::Removing
        {
            break;
        }
    }
    assert_eq!(
        owner.nest().observe_view(projected_view).unwrap().phase(),
        mapping::ViewPhase::Removing
    );
    // A revoked physical use still owns the descriptor and the accepted
    // command until the original device proves drain and translation exit.
    assert_eq!(
        native.advance_requester(binding, source, Fast),
        Ok(external::RequesterProgress::Pending)
    );
    assert_eq!(
        native.advance_view(projected_view, Fast),
        Ok(ViewProgress::Pending)
    );
    assert_ne!(unsafe { pte.read_volatile() }, 0);
    assert_ne!(
        owner.nest().locate(owner.id()).advance_revoke(&sweep, Fast),
        Ok(mapping::RevocationProgress::Settled)
    );
    assert!(
        cell_access::root(supply, &object, physical.pend_id())
            .reclaim(Fast)
            .is_err()
    );
    device::HOLD_DRAIN.store(false, Ordering::Release);
    returned(native, binding, source);
    assert_eq!(
        native.advance_view(projected_view, Fast),
        Ok(ViewProgress::Removed)
    );
    assert_eq!(unsafe { pte.read_volatile() }, 0);
    assert!((0..16).any(|_| {
        owner
            .nest()
            .locate(owner.id())
            .advance_revoke(&sweep, Fast)
            .unwrap()
            == mapping::RevocationProgress::Settled
    }));
    cell_access::root(supply, &object, physical.pend_id())
        .reclaim(Fast)
        .unwrap();
    assert_eq!(
        owner.nest().observe_view(inline).unwrap().phase(),
        mapping::ViewPhase::Active
    );
    assert_eq!(
        unsafe { (ADDRESS as *const u32).read_volatile() },
        0x19ba_4f20
    );
    owner
        .nest()
        .settle_requester_exclusion(duty, source)
        .unwrap();
    owner.nest().unproject(inline, 1).unwrap();
    assert_eq!(
        unsafe { owner.advance_view(inline, Fast) },
        Ok(ViewProgress::Removed)
    );
    cpu.release().unwrap();
    cell_access::root(supply, &object, cpu.pend_id())
        .reclaim(Fast)
        .unwrap();
    object.revoke(Fast).unwrap();
    assert!((0..16).any(|_| object.advance(Fast).unwrap() == ObjectProgress::Detached));
    let original = OBJECT.returned().unwrap().unwrap();
    original.take().unwrap().release(Fast).ok().unwrap();
    original.retire(Fast).unwrap();
    let mut material = None;
    unsafe { RETURN.retire(cell, &mut material, Fast) }.unwrap();
    let mut receipt = None;
    unsafe { material.unwrap().begin_return(&mut receipt) }
        .ok()
        .unwrap();
    let receipt = receipt.unwrap();
    let original = receipt.finish(Fast).unwrap();
    assert_eq!(original.allocation, allocation);
    assert_eq!(original.physical, range);
    receipt.acknowledge().unwrap();
    assert_eq!(tree.allowance.balance(), Ok(before));
    home.begin_close().unwrap();
    assert!((0..16).any(|_| home.advance_close(Fast).unwrap() == CloseProgress::Retired));
    metal::boot::treaty::write(
        "PASS shared-device physical-revoke=1 command-drain=1 retained-leaf=1 sibling-live=1 refund=1\n",
    );
}
