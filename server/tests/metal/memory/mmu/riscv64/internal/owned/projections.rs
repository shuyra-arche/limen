//! Two separately granted, actual ordinary views of one address and Cell.
use super::*;
use limen_server::{
    basis::{
        cell::{self, AccessId, AccessPreparation, AccessStorage, CellConstruction, Rights},
        nest::{
            CpuContextSlot, MappingRetirement, Placement, ProjectRequest, ProjectionId,
            ProjectionProgress,
        },
        pend::{BranchRevoker, HoldingAccess},
    },
    metal::sync::treaty::TurnLock,
};
use limen_treaty::model::{ByteOffset, ByteRange};

static SOURCE: CellConstruction = CellConstruction::new();
static SPEND: InitialSpend = InitialSpend::for_cells();
static ALLOCATION: AllocationConstruction = AllocationConstruction::new();
static PRIMARY: AccessPreparation = AccessPreparation::new();
static PEER: AccessPreparation = AccessPreparation::new();
static mut ACCESSES: AccessStorage<3> = AccessStorage::new();
static mut SLOT: MaybeUninit<CellSlot> = MaybeUninit::uninit();
static RECEIPT: MappingRetirement = MappingRetirement::new();
const ADDRESS: u64 = ALIAS + PAGE;

enum Command {
    Project(ProjectRequest, AccessId),
    Advance(ProjectionId, ProjectionProgress),
    Read(u64),
}

static COMMAND: TurnLock<Option<Command>> = TurnLock::new(None);
static RESULT: TurnLock<Option<Result<ProjectionId, nest::Error>>> = TurnLock::new(None);

fn issue(command: Command) {
    COMMAND
        .acquire(|s| assert!(s.replace(command).is_none()))
        .unwrap();
    smp::run_projection();
}

fn project(request: ProjectRequest, access: AccessId) -> Result<ProjectionId, nest::Error> {
    issue(Command::Project(request, access));
    RESULT.acquire(|s| s.take().unwrap()).unwrap()
}

pub(super) fn on_peer(slot: &CpuContextSlot) {
    match COMMAND.acquire(|s| s.take().unwrap()).unwrap() {
        Command::Project(request, access) => {
            let result = unsafe { slot.project(request, &PEER, access, Fast) };
            RESULT
                .acquire(|s| assert!(s.replace(result).is_none()))
                .unwrap();
        }
        Command::Advance(id, expected) => {
            assert_eq!(unsafe { slot.advance_projection(id, Fast) }, Ok(expected));
        }
        Command::Read(expected) => {
            unsafe { mapping::image::expect_store_fault(ADDRESS) };
            assert_eq!(unsafe { (ADDRESS as *const u64).read_volatile() }, expected);
        }
    }
}

#[inline(never)]
pub(super) fn check(
    owner: &mut LocalNest<'_, '_>,
    issuer: &NestIssuer,
    tree: &Tree<'_>,
    other: &Tree<'_>,
    context: nest::ContextId,
    grant: HoldingAccess<nest::ContextPermit>,
    inspect: HoldingAccess<nest::ContextPermit>,
    admin: HoldingAccess<nest::ContextPermit>,
    revoker: BranchRevoker,
    close_context: impl FnOnce(&mut LocalNest<'_, '_>, ProjectionId),
) {
    let start = BASE + (PAGES as u64 - 2) * PAGE;
    assert!(start >= BASE + (BACKING + TABLE_SLOTS) as u64 * PAGE);
    let before = tree.allowance.balance().unwrap();
    let cell_slot = unsafe {
        (&mut *(&raw mut SLOT)).write(CellSlot::for_cells(&mut *(&raw mut ACCESSES)).unwrap())
    };
    let (cell, allocation) = unsafe {
        mapping::publish_data(
            tree.allowance,
            extent(start, start + 2 * PAGE),
            mapped,
            cell_slot,
            &SPEND,
            &ALLOCATION,
            &SOURCE,
        )
    };
    let bytes = ByteRange::new(ByteOffset::new(0), ByteOffset::new(PAGE)).unwrap();
    let wrong_bytes = ByteRange::new(ByteOffset::new(PAGE), ByteOffset::new(2 * PAGE)).unwrap();
    let address = InternalAddress::new(ADDRESS);
    let primary_table = tree.find(0, ADDRESS).unwrap();
    let peer_table = other.find(0, ADDRESS).unwrap();
    let descriptor = |table: Node| unsafe { mapping::descriptor((table.store, table.id), ADDRESS) };
    check_reserved(owner, issuer, cell, context, grant, admin);
    for primary_first in [true, false] {
        let access = SOURCE
            .prepare(
                cell,
                bytes,
                cell::AccessRequest::for_context(owner.context(), Rights::READ_WRITE),
                &PRIMARY,
                Fast,
            )
            .unwrap();
        let mapping =
            unsafe { owner.map(Placement::Standalone, address, &PRIMARY, access, Fast) }.unwrap();
        let inline = mapping.projection();
        assert_eq!(
            unsafe { owner.advance_projection(inline, Fast) },
            Ok(ProjectionProgress::Active)
        );
        let request = owner
            .prepare_project(mapping, context, grant, Rights::READ)
            .unwrap();
        let wrong_scope = owner
            .prepare_project(mapping, context, inspect, Rights::READ)
            .unwrap();
        let prepare = |bytes| {
            SOURCE
                .prepare(
                    cell,
                    bytes,
                    cell::AccessRequest::for_context(context, Rights::READ),
                    &PEER,
                    Fast,
                )
                .unwrap()
        };
        let wrong = prepare(wrong_bytes);
        assert_eq!(project(request, wrong), Err(nest::Error::Scope));
        PEER.cancel(wrong, Fast).unwrap();
        let read = prepare(bytes);
        assert_eq!(project(wrong_scope, read), Err(nest::Error::Scope));
        assert_eq!(PEER.observe(), Ok(Some(read)));
        let mut additional = project(request, read).unwrap();
        if primary_first {
            // Cancel before Make, then acquire the same endpoints in a fresh sparse generation.
            let stale = additional;
            owner.unproject(stale, 1).unwrap();
            issue(Command::Advance(stale, ProjectionProgress::Removed));
            assert_eq!(descriptor(peer_table), 0);
            additional = project(request, prepare(bytes)).unwrap();
            assert_ne!(stale, additional);
            assert_eq!(owner.unproject(stale, 1), Err(nest::Error::Gone));
            let duplicate = prepare(bytes);
            assert_eq!(project(request, duplicate), Err(nest::Error::Conflict));
            PEER.cancel(duplicate, Fast).unwrap();
        }
        assert_ne!(inline, additional);
        assert_eq!(additional.context(), context);
        assert_eq!(additional.mapping(), mapping);
        issue(Command::Advance(additional, ProjectionProgress::Active));
        let pte = FORMAT
            .leaf(PhysicalAddress::new(start), 0, LeafAccess::ReadOnly)
            .unwrap();
        assert_eq!(descriptor(peer_table), pte);
        let value = if primary_first { 0x5198 } else { 0x7359 };
        unsafe { (ADDRESS as *mut u64).write_volatile(value) };
        assert_eq!(unsafe { (ADDRESS as *const u64).read_volatile() }, value);
        issue(Command::Read(value));
        owner
            .observe_retirement(mapping, 1, &RECEIPT, Fast)
            .unwrap();
        if primary_first {
            owner.unproject(inline, 1).unwrap();
            assert_eq!(
                unsafe { owner.advance_projection(inline, Fast) },
                Ok(ProjectionProgress::Removed)
            );
            assert_eq!(owner.observe_projection(inline), Err(nest::Error::Gone));
            assert_eq!(descriptor(primary_table), 0);
            assert!(owner.mapping_at(address).unwrap().is_some());
            assert!(RECEIPT.observe(mapping).unwrap().is_none());
            issue(Command::Read(value));
            owner.unproject(additional, 1).unwrap();
            let closed = prepare(bytes);
            assert!(matches!(project(request, closed), Err(nest::Error::Shut)));
            PEER.cancel(closed, Fast).unwrap();
            issue(Command::Advance(additional, ProjectionProgress::Removed));
        } else {
            let sweep = revoker.revoke().unwrap();
            for _ in 0..12 {
                owner.advance_revoke(&sweep, Fast).unwrap();
                if owner.observe_projection(additional).unwrap().phase
                    == nest::ProjectionPhase::Removing
                {
                    break;
                }
            }
            assert_eq!(
                owner.observe_projection(additional).unwrap().phase,
                nest::ProjectionPhase::Removing
            );
            issue(Command::Advance(additional, ProjectionProgress::Removed));
            assert_eq!(owner.observe_projection(additional), Err(nest::Error::Gone));
            assert_eq!(descriptor(peer_table), 0);
            assert!(RECEIPT.observe(mapping).unwrap().is_none());
            unsafe { (ADDRESS as *mut u64).write_volatile(value + 1) };
            assert_eq!(
                unsafe { (ADDRESS as *const u64).read_volatile() },
                value + 1
            );
            let read = prepare(bytes);
            assert!(matches!(project(request, read), Err(nest::Error::Pend(_))));
            PEER.cancel(read, Fast).unwrap();
            owner.begin_unmap(mapping).unwrap();
            assert_eq!(
                unsafe { owner.advance_projection(inline, Fast) },
                Ok(ProjectionProgress::Removed)
            );
        }
        assert_eq!(descriptor(primary_table), 0);
        assert_eq!(descriptor(peer_table), 0);
        assert_eq!(owner.mapping_at(address), Ok(None));
        let receipt = RECEIPT.observe(mapping).unwrap().unwrap();
        assert_eq!(receipt.mapping, mapping);
        RECEIPT.acknowledge(receipt).unwrap();
    }
    // Retain a third pair while a genuine accepted Unit reaches Ending. The
    // scheduler can discover the original leaf and withdraw it during close.
    let access = SOURCE
        .prepare(
            cell,
            bytes,
            cell::AccessRequest::for_context(owner.context(), Rights::READ_WRITE),
            &PRIMARY,
            Fast,
        )
        .unwrap();
    let mapping =
        unsafe { owner.map(Placement::Standalone, address, &PRIMARY, access, Fast) }.unwrap();
    let inline = mapping.projection();
    assert_eq!(
        unsafe { owner.advance_projection(inline, Fast) },
        Ok(ProjectionProgress::Active)
    );
    let request = owner
        .prepare_project(mapping, context, admin, Rights::READ)
        .unwrap();
    let wrong = SOURCE
        .prepare(
            cell,
            bytes,
            cell::AccessRequest::for_context(context, Rights::READ_WRITE),
            &PEER,
            Fast,
        )
        .unwrap();
    assert_eq!(project(request, wrong), Err(nest::Error::Scope));
    PEER.cancel(wrong, Fast).unwrap();
    let read = SOURCE
        .prepare(
            cell,
            bytes,
            cell::AccessRequest::for_context(context, Rights::READ),
            &PEER,
            Fast,
        )
        .unwrap();
    let additional = project(request, read).unwrap();
    issue(Command::Advance(additional, ProjectionProgress::Active));
    close_context(owner, additional);
    assert_eq!(owner.observe_projection(additional), Err(nest::Error::Gone));
    assert_eq!(owner.mapping_at(address).unwrap().unwrap().id, mapping);
    unsafe { (ADDRESS as *mut u64).write_volatile(0xca11) };
    assert_eq!(unsafe { (ADDRESS as *const u64).read_volatile() }, 0xca11);
    owner.begin_unmap(mapping).unwrap();
    assert_eq!(
        unsafe { owner.advance_projection(inline, Fast) },
        Ok(ProjectionProgress::Removed)
    );
    SOURCE.shut(cell, Fast).unwrap();
    SOURCE.release(cell).unwrap();
    let mut material = None;
    unsafe { SOURCE.retire(cell, &mut material, Fast) }.unwrap();
    let mut receipt = None;
    unsafe { material.unwrap().begin_return(&mut receipt) }
        .ok()
        .unwrap();
    let receipt = receipt.unwrap();
    assert_eq!(receipt.finish(Fast).unwrap().allocation, allocation);
    receipt.acknowledge().unwrap();
    assert_eq!(tree.allowance.balance(), Ok(before));
    limen_server::metal::platform::boot::treaty::write(
        "PASS nest-dual-projection same-cell=1 same-va=1 rw-r=1 peer-store-fault=1 primary-first=1 peer-first=1 context-close=1 exact-refund=1\n",
    );
}

// Each leaf has its own registration under the reservation branch. The
// secondary has a second, independent registration under its Context branch.
#[inline(never)]
fn check_reserved(
    owner: &mut LocalNest<'_, '_>,
    issuer: &NestIssuer,
    cell: cell::CellId,
    context: nest::ContextId,
    project_grant: HoldingAccess<nest::ContextPermit>,
    admin: HoldingAccess<nest::ContextPermit>,
) {
    static ROOT: DirectSlot<nest::NestReserve> = DirectSlot::new();
    static LEAF: DirectSlot<nest::NestReserve> = DirectSlot::new();
    static CONTEXT: DirectSlot<nest::ContextPermit> = DirectSlot::new();
    let address = InternalAddress::new(ADDRESS);
    let range = address.range(ByteLength::new(PAGE)).unwrap();
    let bytes = ByteRange::new(ByteOffset::new(0), ByteOffset::new(PAGE)).unwrap();
    let (root, ancestor) = issuer.issue_reserve(&ROOT, range, Fast).unwrap();
    let (leaf, _) = issuer.derive_reserve(root, &LEAF, range, Fast).unwrap();
    let span = owner.reserve_span_authorized(range, leaf, Fast).unwrap();
    let primary = SOURCE
        .prepare(
            cell,
            bytes,
            cell::AccessRequest::for_context(owner.context(), Rights::READ_WRITE),
            &PRIMARY,
            Fast,
        )
        .unwrap();
    let mapping =
        unsafe { owner.map(Placement::Reserved(span), address, &PRIMARY, primary, Fast) }.unwrap();
    let inline = mapping.projection();
    assert_eq!(
        unsafe { owner.advance_projection(inline, Fast) },
        Ok(ProjectionProgress::Active)
    );
    let (grant, revoker) = owner
        .derive_context(project_grant, &CONTEXT, nest::ContextRights::Project, Fast)
        .unwrap();
    let access = || {
        SOURCE
            .prepare(
                cell,
                bytes,
                cell::AccessRequest::for_context(context, Rights::READ),
                &PEER,
                Fast,
            )
            .unwrap()
    };
    let first = owner
        .prepare_project(mapping, context, grant, Rights::READ)
        .unwrap();
    let extra = project(first, access()).unwrap();
    issue(Command::Advance(extra, ProjectionProgress::Active));
    unsafe { (ADDRESS as *mut u64).write_volatile(71) };
    issue(Command::Read(71));
    let _context_sweep = revoker.revoke().unwrap();
    issue(Command::Advance(extra, ProjectionProgress::Removed));
    assert_eq!(
        owner.observe_span(span).unwrap().phase,
        nest::SpanPhase::Open
    );
    unsafe { (ADDRESS as *mut u64).write_volatile(72) };
    assert_eq!(unsafe { (ADDRESS as *const u64).read_volatile() }, 72);
    let next = owner
        .prepare_project(mapping, context, admin, Rights::READ)
        .unwrap();
    let extra = project(next, access()).unwrap();
    issue(Command::Advance(extra, ProjectionProgress::Active));
    issue(Command::Read(72));
    let sweep = ancestor.revoke().unwrap();
    for _ in 0..32 {
        owner.advance_revoke(&sweep, Fast).unwrap();
        if owner.observe_span(span).unwrap().phase == nest::SpanPhase::Shutting
            && owner.observe_projection(extra).unwrap().phase == nest::ProjectionPhase::Removing
        {
            break;
        }
    }
    assert_eq!(
        owner.observe_span(span).unwrap().phase,
        nest::SpanPhase::Shutting
    );
    assert_eq!(
        owner.observe_projection(extra).unwrap().phase,
        nest::ProjectionPhase::Removing
    );
    assert_eq!(
        unsafe { owner.advance_revoked_span(span, Fast) },
        Ok(Progress::Pending)
    );
    assert_eq!(owner.observe_projection(inline), Err(nest::Error::Gone));
    assert_eq!(
        unsafe { owner.advance_revoked_span(span, Fast) },
        Ok(Progress::Pending)
    );
    assert!(owner.mapping_at(address).unwrap().is_some());
    issue(Command::Advance(extra, ProjectionProgress::Removed));
    assert_eq!(
        unsafe { owner.advance_revoked_span(span, Fast) },
        Ok(Progress::Retired)
    );
    assert_eq!(owner.mapping_at(address), Ok(None));
    grant.release().unwrap();
    leaf.release().unwrap();
    root.release().unwrap();
    limen_server::metal::platform::boot::treaty::write(
        "PASS reserved-dual context-only=1 original-span=1 ancestor-denied=1 independent-drain=1 span-retired=1\n",
    );
}
