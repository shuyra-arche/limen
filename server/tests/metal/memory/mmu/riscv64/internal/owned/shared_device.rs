//! Shared physical authority for a real CPU and device projection.
use super::*;
use core::sync::atomic::Ordering;
use limen_server::basis::{
    cage::{ObjectProgress, ObjectSlot},
    cell::{CellObject, CellPermit, CellReturn},
};

#[path = "../../../../../../basis/ordinary_ram/allocation.rs"]
mod allocation;

#[inline(never)]
pub(super) fn check(
    owner: &mut Custody<'_, '_>,
    native: &mut external::Custody,
    tree: &Tree<'_>,
    slot: &'static CellSlot,
    range: PhysicalRange,
    source: &'static external::RequesterSlot,
    admin: pend::HoldingAccess<nest::ContextPermit>,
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
    static CPU_ACCESS: AccessPreparation = AccessPreparation::new();
    static DEVICE_ACCESS: AccessPreparation = AccessPreparation::new();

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
    let request = AccessRequest::for_admitted(
        owner.context(),
        owner.qualification().id(),
        Rights::READ_WRITE,
    );
    let (cpu, _) = object
        .issue_pooled_access(RootSupply::new(supply, &CPU), bytes, request, Fast)
        .unwrap();
    let access = CPU_ACCESS.prepare(cpu, bytes, request, Fast).unwrap();
    let inline = unsafe {
        owner.map(
            Placement::Standalone,
            InternalAddress::new(ADDRESS),
            &CPU_ACCESS,
            access,
            Fast,
        )
    }
    .unwrap();
    assert_eq!(
        unsafe { owner.advance_projection(inline, Fast) },
        Ok(ProjectionProgress::Active)
    );
    let context = native.context();
    let request = AccessRequest::for_requester(context, source.id(), Rights::READ);
    let (physical, revoke) = object
        .issue_pooled_access(RootSupply::new(supply, &DEVICE), bytes, request, Fast)
        .unwrap();
    let access = DEVICE_ACCESS
        .prepare(physical, bytes, request, Fast)
        .unwrap();
    let projection = native
        .project(
            inline.mapping(),
            context,
            admin,
            source,
            &DEVICE_ACCESS,
            access,
            Fast,
        )
        .unwrap();
    let duty = native
        .prepay_requester_exclusion(projection, source)
        .unwrap();
    let binding = arm(native, projection, admin, source);
    unsafe { (ADDRESS as *mut u32).write_volatile(0x19ba_4f20) };
    physical.release().unwrap();
    assert!(
        cell_access::root(supply, &object, physical.pend_id())
            .reclaim(Fast)
            .is_err()
    );
    device::HOLD_DRAIN.store(true, Ordering::Release);
    unsafe {
        native.submit_command(
            binding,
            source,
            ByteLength::new(4),
            Direction::ReadMemory,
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
            .advance_revoke(owner.id(), &sweep, Fast)
            .unwrap();
        if owner.nest().observe_projection(projection).unwrap().phase
            == nest::ProjectionPhase::Removing
        {
            break;
        }
    }
    assert_eq!(
        owner.nest().observe_projection(projection).unwrap().phase,
        nest::ProjectionPhase::Removing
    );
    // A revoked physical use still owns the descriptor and the accepted
    // command until the original device proves drain and translation exit.
    assert_eq!(
        native.advance_requester(binding, source, Fast),
        Ok(external::RequesterProgress::Pending)
    );
    assert_eq!(
        native.advance_projection(projection, Fast),
        Ok(ProjectionProgress::Pending)
    );
    assert_ne!(unsafe { pte.read_volatile() }, 0);
    assert_ne!(
        owner.nest().advance_revoke(owner.id(), &sweep, Fast),
        Ok(nest::RevocationProgress::Settled)
    );
    assert!(
        cell_access::root(supply, &object, physical.pend_id())
            .reclaim(Fast)
            .is_err()
    );
    device::HOLD_DRAIN.store(false, Ordering::Release);
    returned(native, binding, source);
    assert_eq!(
        native.advance_projection(projection, Fast),
        Ok(ProjectionProgress::Removed)
    );
    assert_eq!(unsafe { pte.read_volatile() }, 0);
    assert!((0..16).any(|_| {
        owner
            .nest()
            .advance_revoke(owner.id(), &sweep, Fast)
            .unwrap()
            == nest::RevocationProgress::Settled
    }));
    cell_access::root(supply, &object, physical.pend_id())
        .reclaim(Fast)
        .unwrap();
    assert_eq!(
        owner.nest().observe_projection(inline).unwrap().phase,
        nest::ProjectionPhase::Active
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
        unsafe { owner.advance_projection(inline, Fast) },
        Ok(ProjectionProgress::Removed)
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
    limen_server::metal::platform::boot::treaty::write(
        "PASS shared-device physical-revoke=1 command-drain=1 retained-leaf=1 sibling-live=1 refund=1\n",
    );
}
