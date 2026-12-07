//! Two separately granted, actual ordinary views of one address and Cell.
use super::*;
use limen_server::cross::mapping::internal::ContextSlot;
use limen_server::cross::mapping::internal::Custody;
use limen_server::{
    basis::{
        cage::{CageOwner, ObjectProgress, ObjectSlot, Published},
        cell::{
            self, AccessId, AccessPreparation, AccessStorage, CellObject, CellPermit, CellReturn,
            Rights,
        },
        nest::{MappingRetirement, Placement, ProjectRequest, ProjectionId, ProjectionProgress},
        pend::{BranchRevoker, HoldingAccess},
    },
    metal::{memory::allocator::treaty::AllocationId, sync::treaty::TurnLock},
};
use limen_treaty::model::{ByteOffset, ByteRange};

#[path = "../../../../../../basis/ordinary_ram/allocation.rs"]
mod allocation;

static HOME: CageStorage = CageStorage::new();
static OBJECT: ObjectSlot<CellObject> = ObjectSlot::new();
static RETURN: CellReturn = CellReturn::new();
static PRIMARY_PHYSICAL: HoldingSlot<CellPermit> = HoldingSlot::new();
static PEER_PHYSICAL: HoldingSlot<CellPermit> = HoldingSlot::new();
static SPEND: InitialSpend = InitialSpend::for_cells();
static ALLOCATION: AllocationConstruction = AllocationConstruction::new();
static PRIMARY: AccessPreparation = AccessPreparation::new();
static PEER: AccessPreparation = AccessPreparation::new();
static mut ACCESSES: AccessStorage<3> = AccessStorage::new();
static mut SLOT: MaybeUninit<CellSlot> = MaybeUninit::uninit();
static FIRST_REMOVAL: nest::ProjectionRetirement = nest::ProjectionRetirement::new();
static RECEIPT: MappingRetirement = MappingRetirement::new();
const ADDRESS: u64 = ALIAS + PAGE;

#[derive(Clone, Copy)]
struct PhysicalGrants {
    primary: HoldingAccess<CellPermit>,
    peer: HoldingAccess<CellPermit>,
}

#[inline(never)]
fn publish_cell(
    tree: &Tree<'_>,
    slot: &'static CellSlot,
    start: u64,
) -> (CageOwner, Published<CellObject>, cell::CellId, AllocationId) {
    let (material, spending, closing) = unsafe {
        allocation::allocate(
            tree.allowance,
            extent(start, start + 2 * PAGE),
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
    (home, object, cell, allocation)
}

#[inline(never)]
fn return_cell(
    home: CageOwner,
    object: Published<CellObject>,
    cell: cell::CellId,
    allocation: AllocationId,
    physical: PhysicalGrants,
    supply: &'static PendPool<CellPermit>,
) {
    physical.primary.release().unwrap();
    physical.peer.release().unwrap();
    object.revoke(Fast).unwrap();
    assert!((0..16).any(|_| object.advance(Fast).unwrap() == ObjectProgress::Detached));
    let returned = OBJECT.returned().unwrap().unwrap();
    let original = returned.take().unwrap();
    assert_eq!(original.id(), cell);
    original.release(Fast).ok().unwrap();
    cell_access::root(supply, &object, physical.primary.pend_id())
        .reclaim(Fast)
        .unwrap();
    cell_access::root(supply, &object, physical.peer.pend_id())
        .reclaim(Fast)
        .unwrap();
    returned.retire(Fast).unwrap();
    let mut material = None;
    unsafe { RETURN.retire(cell, &mut material, Fast) }.unwrap();
    let mut receipt = None;
    unsafe { material.unwrap().begin_return(&mut receipt) }
        .ok()
        .unwrap();
    let receipt = receipt.unwrap();
    assert_eq!(receipt.finish(Fast).unwrap().allocation, allocation);
    receipt.acknowledge().unwrap();
    home.begin_close().unwrap();
    assert!((0..16).any(|_| home.advance_close(Fast).unwrap() == CloseProgress::Retired));
}

enum Command {
    Project(ProjectRequest, AccessId, &'static AccessPreparation),
    Publish(
        nest::ContextId,
        nest::RecoveryAttempt,
        nest::RecoveryInput,
        &'static AccessPreparation,
        HoldingAccess<nest::ContextPermit>,
    ),
    ReadWord(u64, u64),
    Protect(
        nest::ProtectRequest,
        Option<AccessId>,
        Result<u64, nest::Error>,
    ),
    Advance(ProjectionId, ProjectionProgress),
    DenyUnit(nest::ContextId, nest::Error),
    Write(u64),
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
    project_from(request, access, &PEER)
}
pub(super) fn project_from(
    request: ProjectRequest,
    access: AccessId,
    receiver: &'static AccessPreparation,
) -> Result<ProjectionId, nest::Error> {
    issue(Command::Project(request, access, receiver));
    RESULT.acquire(|s| s.take().unwrap()).unwrap()
}

pub(super) fn publish(
    context: nest::ContextId,
    attempt: nest::RecoveryAttempt,
    input: nest::RecoveryInput,
    receiver: &'static AccessPreparation,
    permit: HoldingAccess<nest::ContextPermit>,
) -> Result<nest::ProjectionId, nest::Error> {
    issue(Command::Publish(context, attempt, input, receiver, permit));
    RESULT.acquire(|s| s.take().unwrap()).unwrap()
}
pub(super) fn advance(id: ProjectionId, progress: ProjectionProgress) {
    issue(Command::Advance(id, progress));
}
pub(super) fn narrow(request: nest::ProtectRequest, next_revision: u64) {
    issue(Command::Protect(request, None, Ok(next_revision)));
}
pub(super) fn read_word(address: u64, value: u64) {
    issue(Command::ReadWord(address, value));
}

pub(super) fn on_peer(slot: &ContextSlot) {
    match COMMAND.acquire(|s| s.take().unwrap()).unwrap() {
        Command::Project(request, access, receiver) => {
            let result = unsafe { slot.project(request, receiver, access, Fast) };
            RESULT
                .acquire(|s| assert!(s.replace(result).is_none()))
                .unwrap();
        }
        Command::Publish(context, attempt, input, receiver, permit) => {
            let result =
                unsafe { slot.publish_recovery(context, attempt, input, receiver, permit, Fast) };
            RESULT
                .acquire(|s| assert!(s.replace(result.map(|m| m)).is_none()))
                .unwrap();
        }
        Command::ReadWord(address, expected) => {
            assert_eq!(unsafe { (address as *const u64).read_volatile() }, expected);
        }
        Command::Advance(id, expected) => {
            assert_eq!(unsafe { slot.advance_projection(id, Fast) }, Ok(expected));
        }
        Command::Protect(request, input, expected) => {
            assert_eq!(
                slot.begin_protect(request, input.map(|id| (&PEER, id)), Fast),
                expected
            );
        }
        Command::DenyUnit(context, expected) => smp::deny_new_unit(context, expected),
        Command::Write(value) => unsafe { (ADDRESS as *mut u64).write_volatile(value) },
        Command::Read(expected) => {
            unsafe { mapping::image::expect_store_fault(ADDRESS) };
            assert_eq!(unsafe { (ADDRESS as *const u64).read_volatile() }, expected);
        }
    }
}

// A physical branch revokes exactly its own view, not the address relation
// or its independently admitted sibling in another native context.
#[inline(never)]
fn check_shared_project(
    owner: &mut Custody<'_, '_>,
    tree: &Tree<'_>,
    context: nest::ContextId,
    project_grant: HoldingAccess<nest::ContextPermit>,
    slot: &'static CellSlot,
    start: u64,
    supply: &'static PendPool<CellPermit>,
) {
    static SPEND: InitialSpend = InitialSpend::for_cells();
    static ALLOCATION: AllocationConstruction = AllocationConstruction::new();
    static HOME: CageStorage = CageStorage::new();
    static OBJECT: ObjectSlot<CellObject> = ObjectSlot::new();
    static RETURN: CellReturn = CellReturn::new();
    static FIRST: HoldingSlot<CellPermit> = HoldingSlot::new();
    static SECOND: HoldingSlot<CellPermit> = HoldingSlot::new();

    let before = tree.allowance.balance().unwrap();
    let physical = extent(start, start + 2 * PAGE);
    let (material, spending, closing) =
        unsafe { allocation::allocate(tree.allowance, physical, mapped, &SPEND, &ALLOCATION) };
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
    let bytes = ByteRange::new(ByteOffset::new(0), ByteOffset::new(PAGE)).unwrap();
    let qualification = owner.qualification().id();
    let primary_request =
        cell::AccessRequest::for_admitted(owner.context(), qualification, Rights::READ_WRITE);
    let peer_request = cell::AccessRequest::for_admitted(context, qualification, Rights::READ);
    let (primary, _) = object
        .issue_access(
            RootSupply::new(supply, &FIRST),
            bytes,
            primary_request,
            Fast,
        )
        .unwrap();
    let (peer, revoke) = object
        .issue_access(RootSupply::new(supply, &SECOND), bytes, peer_request, Fast)
        .unwrap();
    let input = PRIMARY
        .prepare(primary, bytes, primary_request, Fast)
        .unwrap();
    let inline = unsafe {
        owner.map(
            Placement::Standalone,
            InternalAddress::new(ADDRESS),
            &PRIMARY,
            input,
            Fast,
        )
    }
    .unwrap();
    assert_eq!(
        unsafe { owner.advance_projection(inline, Fast) },
        Ok(ProjectionProgress::Active)
    );
    let request = owner
        .nest()
        .prepare_project(inline.mapping(), context, project_grant, Rights::READ)
        .unwrap();
    let input = PEER.prepare(peer, bytes, peer_request, Fast).unwrap();
    let additional = project(request, input).unwrap();
    issue(Command::Advance(additional, ProjectionProgress::Active));
    unsafe { (ADDRESS as *mut u64).write_volatile(0x91) };
    read_word(ADDRESS, 0x91);
    primary.release().unwrap();
    peer.release().unwrap();
    assert!(
        cell_access::root(supply, &object, primary.pend_id())
            .reclaim(Fast)
            .is_err()
    );
    assert!(
        cell_access::root(supply, &object, peer.pend_id())
            .reclaim(Fast)
            .is_err()
    );

    let sweep = revoke.revoke().unwrap();
    for _ in 0..16 {
        owner
            .nest()
            .advance_revoke(owner.id(), &sweep, Fast)
            .unwrap();
        if owner.nest().observe_projection(additional).unwrap().phase
            == nest::ProjectionPhase::Removing
        {
            break;
        }
    }
    assert_eq!(
        owner.nest().observe_projection(additional).unwrap().phase,
        nest::ProjectionPhase::Removing
    );
    issue(Command::Advance(additional, ProjectionProgress::Removed));
    assert_eq!(
        owner.nest().observe_projection(inline).unwrap().phase,
        nest::ProjectionPhase::Active
    );
    assert_eq!(unsafe { (ADDRESS as *const u64).read_volatile() }, 0x91);
    assert_eq!(
        owner.nest().mapping_projection_counts(inline.mapping()),
        Ok((1, 1))
    );
    for _ in 0..16 {
        if owner
            .nest()
            .advance_revoke(owner.id(), &sweep, Fast)
            .unwrap()
            == nest::RevocationProgress::Settled
        {
            break;
        }
    }
    cell_access::root(supply, &object, peer.pend_id())
        .reclaim(Fast)
        .unwrap();
    assert!(
        cell_access::root(supply, &object, primary.pend_id())
            .reclaim(Fast)
            .is_err()
    );
    owner.nest().unproject(inline, 1).unwrap();
    assert_eq!(
        unsafe { owner.advance_projection(inline, Fast) },
        Ok(ProjectionProgress::Removed)
    );
    cell_access::root(supply, &object, primary.pend_id())
        .reclaim(Fast)
        .unwrap();
    object.revoke(Fast).unwrap();
    assert!((0..16).any(|_| object.advance(Fast).unwrap() == ObjectProgress::Detached));
    let returned = OBJECT.returned().unwrap().unwrap();
    returned.take().unwrap().release(Fast).ok().unwrap();
    returned.retire(Fast).unwrap();
    let mut retired = None;
    unsafe { RETURN.retire(cell, &mut retired, Fast) }.unwrap();
    let mut receipt = None;
    unsafe { retired.unwrap().begin_return(&mut receipt) }
        .ok()
        .unwrap();
    let receipt = receipt.unwrap();
    assert_eq!(receipt.finish(Fast).unwrap().allocation, allocation);
    receipt.acknowledge().unwrap();
    assert_eq!(tree.allowance.balance(), Ok(before));
    home.begin_close().unwrap();
    assert!((0..16).any(|_| home.advance_close(Fast).unwrap() == CloseProgress::Retired));
    limen_server::metal::platform::boot::treaty::write(
        "PASS shared-project independent-physical-use=1 peer-revoke=1 sibling-live=1 refund=1\n",
    );
}

#[inline(never)]
pub(super) fn check(
    owner: &mut Custody<'_, '_>,
    tree: &Tree<'_>,
    other: &Tree<'_>,
    context: nest::ContextId,
    grant: HoldingAccess<nest::ContextPermit>,
    inspect: HoldingAccess<nest::ContextPermit>,
    admin: HoldingAccess<nest::ContextPermit>,
    revoker: BranchRevoker,
    bootstrap: HoldingAccess<nest::ContextPermit>,
    supply: &'static PendPool<CellPermit>,
    reserve_supply: &'static PendPool<NestReserve>,
    context_supply: &'static PendPool<nest::ContextPermit>,
    close_context: impl FnOnce(&mut Custody<'_, '_>, ProjectionId, nest::ProtectRequest, AccessId),
) {
    let start = BASE + (PAGES as u64 - 2) * PAGE;
    assert!(start >= BASE + (BACKING + TABLE_SLOTS) as u64 * PAGE);
    let before = tree.allowance.balance().unwrap();
    let cell_slot = unsafe {
        (&mut *(&raw mut SLOT)).write(CellSlot::for_ordinary(&mut *(&raw mut ACCESSES)).unwrap())
    };
    check_shared_project(owner, tree, context, grant, cell_slot, start, supply);
    let (home, object, cell, allocation) = publish_cell(tree, cell_slot, start);
    let full = ByteRange::new(ByteOffset::new(0), ByteOffset::new(2 * PAGE)).unwrap();
    let qualification = owner.qualification().id();
    let primary =
        cell::AccessRequest::for_admitted(owner.context(), qualification, Rights::READ_WRITE);
    let peer = cell::AccessRequest::for_admitted(context, qualification, Rights::READ_WRITE);
    let (primary, _) = object
        .issue_access(
            RootSupply::new(supply, &PRIMARY_PHYSICAL),
            full,
            primary,
            Fast,
        )
        .unwrap();
    let (peer, _) = object
        .issue_access(RootSupply::new(supply, &PEER_PHYSICAL), full, peer, Fast)
        .unwrap();
    let physical = PhysicalGrants { primary, peer };
    let bytes = ByteRange::new(ByteOffset::new(0), ByteOffset::new(PAGE)).unwrap();
    let wrong_bytes = ByteRange::new(ByteOffset::new(PAGE), ByteOffset::new(2 * PAGE)).unwrap();
    let address = InternalAddress::new(ADDRESS);
    let primary_table = tree.find(0, ADDRESS).unwrap();
    let peer_table = other.find(0, ADDRESS).unwrap();
    let descriptor = |table: Node| unsafe { mapping::descriptor((table.store, table.id), ADDRESS) };
    check_reserved(
        owner,
        physical,
        context,
        grant,
        admin,
        peer_table,
        reserve_supply,
        context_supply,
    );
    context_authority::settle(owner.nest(), owner.id(), context_supply);
    for primary_first in [true, false] {
        let access = PRIMARY
            .prepare(
                physical.primary,
                bytes,
                cell::AccessRequest::for_admitted(
                    owner.context(),
                    owner.qualification().id(),
                    Rights::READ_WRITE,
                ),
                Fast,
            )
            .unwrap();
        let mapping =
            unsafe { owner.map(Placement::Standalone, address, &PRIMARY, access, Fast) }.unwrap();
        let inline = mapping;
        assert_eq!(
            unsafe { owner.advance_projection(inline, Fast) },
            Ok(ProjectionProgress::Active)
        );
        assert_eq!(
            owner
                .nest()
                .next_mapping_projection(mapping.mapping(), None),
            Ok(Some(inline))
        );
        assert_eq!(
            owner
                .nest()
                .next_mapping_projection(mapping.mapping(), Some(inline)),
            Ok(None)
        );
        let request = owner
            .nest()
            .prepare_project(mapping.mapping(), context, grant, Rights::READ)
            .unwrap();
        let wrong_scope = owner
            .nest()
            .prepare_project(mapping.mapping(), context, inspect, Rights::READ)
            .unwrap();
        let qualification = owner.qualification().id();
        let prepare = |bytes| {
            PEER.prepare(
                physical.peer,
                bytes,
                if primary_first {
                    cell::AccessRequest::for_units(context, qualification, &[], Rights::READ)
                        .unwrap()
                } else {
                    cell::AccessRequest::for_admitted(context, qualification, Rights::READ)
                },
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
            owner.nest().unproject(stale, 1).unwrap();
            issue(Command::Advance(stale, ProjectionProgress::Removed));
            assert_eq!(descriptor(peer_table), 0);
            additional = project(request, prepare(bytes)).unwrap();
            assert_ne!(stale, additional);
            assert_eq!(owner.nest().unproject(stale, 1), Err(nest::Error::Gone));
            assert_eq!(
                owner.nest().unproject_authorized(stale, 1, admin, Fast),
                Err(nest::Error::Gone)
            );
            let duplicate = prepare(bytes);
            assert_eq!(project(request, duplicate), Err(nest::Error::Conflict));
            PEER.cancel(duplicate, Fast).unwrap();
        }
        assert_eq!(
            owner
                .nest()
                .next_mapping_projection(mapping.mapping(), None),
            Ok(Some(inline))
        );
        assert_eq!(
            owner
                .nest()
                .next_mapping_projection(mapping.mapping(), Some(inline)),
            Ok(Some(additional))
        );
        assert_eq!(
            owner
                .nest()
                .next_mapping_projection(mapping.mapping(), Some(additional)),
            Ok(None)
        );
        assert_ne!(inline, additional);
        assert_eq!(additional.context(), context);
        assert_eq!(additional.mapping(), mapping.mapping());
        if !primary_first {
            issue(Command::DenyUnit(context, nest::Error::Shut));
        }
        issue(Command::Advance(additional, ProjectionProgress::Active));
        if primary_first {
            issue(Command::DenyUnit(context, nest::Error::Scope));
        }
        let pte = FORMAT
            .leaf(PhysicalAddress::new(start), 0, LeafAccess::ReadOnly)
            .unwrap();
        assert_eq!(descriptor(peer_table), pte);
        let value = if primary_first { 0x5198 } else { 0x7359 };
        unsafe { (ADDRESS as *mut u64).write_volatile(value) };
        assert_eq!(unsafe { (ADDRESS as *const u64).read_volatile() }, value);
        issue(Command::Read(value));
        owner
            .nest()
            .observe_retirement(mapping.mapping(), &RECEIPT, Fast)
            .unwrap();
        let first = if primary_first { inline } else { additional };
        assert_eq!(
            owner
                .nest()
                .observe_projection_retirement(first, 2, &FIRST_REMOVAL, Fast),
            Err(nest::Error::Scope)
        );
        owner
            .nest()
            .observe_projection_retirement(first, 1, &FIRST_REMOVAL, Fast)
            .unwrap();
        assert_eq!(FIRST_REMOVAL.observe(first), Ok(None));
        if primary_first {
            owner.nest().unproject(inline, 1).unwrap();
            assert_eq!(
                unsafe { owner.advance_projection(inline, Fast) },
                Ok(ProjectionProgress::Removed)
            );
            assert_eq!(
                owner.nest().observe_projection(inline),
                Err(nest::Error::Gone)
            );
            assert_eq!(descriptor(primary_table), 0);
            assert!(
                owner
                    .nest()
                    .mapping_at(owner.id(), address.into())
                    .unwrap()
                    .is_some()
            );
            let removal = FIRST_REMOVAL.observe(first).unwrap().unwrap();
            assert_eq!(removal.projection, first);
            assert!(RECEIPT.observe(mapping.mapping()).unwrap().is_none());
            issue(Command::Read(value));
            let restore = owner
                .nest()
                .prepare_project(
                    mapping.mapping(),
                    owner.context(),
                    bootstrap,
                    Rights::READ_WRITE,
                )
                .unwrap();
            let input = PRIMARY
                .prepare(
                    physical.primary,
                    bytes,
                    cell::AccessRequest::for_admitted(
                        owner.context(),
                        owner.qualification().id(),
                        Rights::READ_WRITE,
                    ),
                    Fast,
                )
                .unwrap();
            let rebuilt = unsafe { owner.project(restore, &PRIMARY, input, Fast) }.unwrap();
            assert_ne!(rebuilt, inline);
            assert_eq!(
                unsafe { owner.advance_projection(rebuilt, Fast) },
                Ok(ProjectionProgress::Active)
            );
            assert_eq!(unsafe { (ADDRESS as *const u64).read_volatile() }, value);
            assert_eq!(owner.nest().unproject(inline, 1), Err(nest::Error::Gone));
            owner
                .nest()
                .unproject_authorized(rebuilt, 1, bootstrap, Fast)
                .unwrap();
            assert_eq!(
                unsafe { owner.advance_projection(rebuilt, Fast) },
                Ok(ProjectionProgress::Removed)
            );
            let widen = owner
                .nest()
                .prepare_protect(additional, 1, Rights::READ_WRITE, admin)
                .unwrap();
            let input = writable(physical.peer, bytes, context, owner.qualification().id());
            issue(Command::Protect(widen, Some(input), Ok(2)));
            issue(Command::Advance(additional, ProjectionProgress::Pending));
            issue(Command::Advance(additional, ProjectionProgress::Active));
            issue(Command::Write(value + 2));
            assert_eq!(unsafe { (start as *const u64).read_volatile() }, value + 2);
            assert_eq!(
                owner
                    .nest()
                    .next_mapping_projection(mapping.mapping(), None),
                Ok(Some(additional))
            );
            assert_eq!(
                owner
                    .nest()
                    .next_mapping_projection(mapping.mapping(), Some(additional)),
                Ok(None)
            );
            check_unproject(owner, additional, grant, admin, context_supply);
            assert_eq!(
                owner.nest().mapping_projection_counts(mapping.mapping()),
                Ok((0, 1))
            );
            assert_eq!(
                owner
                    .nest()
                    .mapping_at(owner.id(), address.into())
                    .map(|observed| observed.map(|relation| relation.id)),
                Ok(Some(mapping.mapping()))
            );
            assert_eq!(RECEIPT.observe(mapping.mapping()), Ok(None));
            assert!(matches!(
                owner
                    .nest()
                    .prepare_project(mapping.mapping(), context, grant, Rights::READ),
                Err(nest::Error::Shut)
            ));
            let closed = prepare(bytes);
            // The processor still holds the native Break. It refuses a new
            // edit until removal settles; retrying then sees the original gone.
            assert_eq!(project(request, closed), Err(nest::Error::Busy));
            issue(Command::Advance(additional, ProjectionProgress::Removed));
            assert_eq!(project(request, closed), Err(nest::Error::Gone));
            PEER.cancel(closed, Fast).unwrap();
        } else {
            let widen = owner
                .nest()
                .prepare_protect(additional, 1, Rights::READ_WRITE, admin)
                .unwrap();
            let input = writable(physical.peer, bytes, context, owner.qualification().id());
            let sweep = revoker.revoke().unwrap();
            issue(Command::Protect(
                widen,
                Some(input),
                Err(nest::Error::Pend(pend::Error::Revoked)),
            ));
            PEER.cancel(input, Fast).unwrap();
            for _ in 0..12 {
                owner
                    .nest()
                    .advance_revoke(owner.id(), &sweep, Fast)
                    .unwrap();
                if owner.nest().observe_projection(additional).unwrap().phase
                    == nest::ProjectionPhase::Removing
                {
                    break;
                }
            }
            assert_eq!(
                owner.nest().observe_projection(additional).unwrap().phase,
                nest::ProjectionPhase::Removing
            );
            issue(Command::Advance(additional, ProjectionProgress::Removed));
            assert_eq!(
                owner.nest().observe_projection(additional),
                Err(nest::Error::Gone)
            );
            assert_eq!(descriptor(peer_table), 0);
            let removal = FIRST_REMOVAL.observe(first).unwrap().unwrap();
            assert_eq!(removal.projection, first);
            assert!(RECEIPT.observe(mapping.mapping()).unwrap().is_none());
            unsafe { (ADDRESS as *mut u64).write_volatile(value + 1) };
            assert_eq!(
                unsafe { (ADDRESS as *const u64).read_volatile() },
                value + 1
            );
            let read = prepare(bytes);
            assert!(matches!(project(request, read), Err(nest::Error::Pend(_))));
            PEER.cancel(read, Fast).unwrap();
            owner.nest().begin_unmap(mapping.mapping()).unwrap();
            owner.nest().begin_unmap(mapping.mapping()).unwrap();
            assert_eq!(
                owner.nest().mapping_projection_counts(mapping.mapping()),
                Ok((1, 1))
            );
            assert_eq!(
                owner.nest().observe_projection(inline).unwrap().phase,
                nest::ProjectionPhase::Removing
            );
            assert_eq!(
                owner.nest().mapping_projection_counts(mapping.mapping()),
                Ok((0, 1))
            );
            // Re-observing an explicitly closed view cannot decrement K
            // again or discard the retained native retirement obligation.
            assert_eq!(
                owner.nest().observe_projection(inline).unwrap().phase,
                nest::ProjectionPhase::Removing
            );
            assert_eq!(
                owner.nest().mapping_projection_counts(mapping.mapping()),
                Ok((0, 1))
            );
            assert_eq!(
                unsafe { owner.advance_projection(inline, Fast) },
                Ok(ProjectionProgress::Removed)
            );
        }
        assert_eq!(descriptor(primary_table), 0);
        assert_eq!(descriptor(peer_table), 0);
        assert_eq!(
            owner.nest().mapping_at(owner.id(), address.into()),
            Ok(None)
        );
        assert!(matches!(
            owner
                .nest()
                .next_mapping_projection(mapping.mapping(), None),
            Err(nest::Error::Gone)
        ));
        let receipt = RECEIPT.observe(mapping.mapping()).unwrap().unwrap();
        assert_eq!(receipt.mapping, mapping.mapping());
        RECEIPT.acknowledge(receipt).unwrap();
        FIRST_REMOVAL
            .acknowledge(FIRST_REMOVAL.observe(first).unwrap().unwrap())
            .unwrap();
    }
    limen_server::metal::platform::boot::treaty::write(
        "PASS cpu-protect-standalone primary-first=1 peer-write=1 project-ancestor-denied=1 replacement-returned=1\n",
    );
    limen_server::metal::platform::boot::treaty::write(
        "PASS cpu-unproject delegated=1 committed-revision=1 stale=1 revoked-ancestor=1 delegate-lost=1 original-discovered=1 exact-retirement=1\n",
    );
    // Retain a third pair while a genuine accepted Unit reaches Ending. The
    // scheduler can discover the original leaf and withdraw it during close.
    let access = PRIMARY
        .prepare(
            physical.primary,
            bytes,
            cell::AccessRequest::for_admitted(
                owner.context(),
                owner.qualification().id(),
                Rights::READ_WRITE,
            ),
            Fast,
        )
        .unwrap();
    let mapping =
        unsafe { owner.map(Placement::Standalone, address, &PRIMARY, access, Fast) }.unwrap();
    let inline = mapping;
    assert_eq!(
        unsafe { owner.advance_projection(inline, Fast) },
        Ok(ProjectionProgress::Active)
    );
    let request = owner
        .nest()
        .prepare_project(mapping.mapping(), context, admin, Rights::READ)
        .unwrap();
    let wrong = PEER
        .prepare(
            physical.peer,
            bytes,
            cell::AccessRequest::for_admitted(
                context,
                owner.qualification().id(),
                Rights::READ_WRITE,
            ),
            Fast,
        )
        .unwrap();
    assert_eq!(project(request, wrong), Err(nest::Error::Scope));
    PEER.cancel(wrong, Fast).unwrap();
    let read = PEER
        .prepare(
            physical.peer,
            bytes,
            cell::AccessRequest::for_admitted(context, owner.qualification().id(), Rights::READ),
            Fast,
        )
        .unwrap();
    let additional = project(request, read).unwrap();
    issue(Command::Advance(additional, ProjectionProgress::Active));
    let change = owner
        .nest()
        .prepare_protect(additional, 1, Rights::READ_WRITE, admin)
        .unwrap();
    let input = writable(physical.peer, bytes, context, owner.qualification().id());
    close_context(owner, additional, change, input);
    assert_eq!(
        owner.nest().observe_projection(additional),
        Err(nest::Error::Gone)
    );
    assert_eq!(
        owner
            .nest()
            .mapping_at(owner.id(), address.into())
            .unwrap()
            .unwrap()
            .id,
        mapping.mapping()
    );
    unsafe { (ADDRESS as *mut u64).write_volatile(0xca11) };
    assert_eq!(unsafe { (ADDRESS as *const u64).read_volatile() }, 0xca11);
    owner.nest().begin_unmap(mapping.mapping()).unwrap();
    assert_eq!(
        unsafe { owner.advance_projection(inline, Fast) },
        Ok(ProjectionProgress::Removed)
    );
    bootstrap.release().unwrap();
    return_cell(home, object, cell, allocation, physical, supply);
    assert_eq!(tree.allowance.balance(), Ok(before));
    limen_server::metal::platform::boot::treaty::write(
        "PASS nest-dual-projection same-cell=1 same-va=1 rw-r=1 peer-store-fault=1 primary-first=1 peer-first=1 context-close=1 exact-refund=1 last-view-range-retained=1\n",
    );
}

// Each leaf has its own registration under the reservation branch. The
// secondary has a second, independent registration under its Context branch.
#[inline(never)]
fn check_reserved(
    owner: &mut Custody<'_, '_>,
    physical: PhysicalGrants,
    context: nest::ContextId,
    project_grant: HoldingAccess<nest::ContextPermit>,
    admin: HoldingAccess<nest::ContextPermit>,
    peer_table: Node,
    supply: &'static PendPool<NestReserve>,
    context_supply: &'static PendPool<nest::ContextPermit>,
) {
    static ROOT: HoldingSlot<NestReserve> = HoldingSlot::new();
    static LEAF: HoldingSlot<NestReserve> = HoldingSlot::new();
    static CONTEXT: HoldingSlot<nest::ContextPermit> = HoldingSlot::new();
    let address = InternalAddress::new(ADDRESS);
    let range = address.range(ByteLength::new(PAGE)).unwrap();
    let bytes = ByteRange::new(ByteOffset::new(0), ByteOffset::new(PAGE)).unwrap();
    let (root, ancestor) = owner
        .reserve_issuer()
        .issue_reserve(RootSupply::new(supply, &ROOT), range.into(), Fast)
        .unwrap();
    let (leaf, _) = owner
        .reserve_issuer()
        .derive_reserve(root, supply, &LEAF, range.into(), Fast)
        .unwrap();
    let span = owner
        .reserve_span_authorized(range.into(), leaf, Fast)
        .unwrap();
    let primary = PRIMARY
        .prepare(
            physical.primary,
            bytes,
            cell::AccessRequest::for_admitted(
                owner.context(),
                owner.qualification().id(),
                Rights::READ_WRITE,
            ),
            Fast,
        )
        .unwrap();
    let mapping =
        unsafe { owner.map(Placement::Reserved(span), address, &PRIMARY, primary, Fast) }.unwrap();
    let inline = mapping;
    assert_eq!(
        unsafe { owner.advance_projection(inline, Fast) },
        Ok(ProjectionProgress::Active)
    );
    let (grant, revoker) = owner
        .nest()
        .derive_context(
            owner.id(),
            project_grant,
            context_supply,
            &CONTEXT,
            nest::ContextRights::only(nest::ContextOperation::Project),
            Fast,
        )
        .unwrap();
    let qualification = owner.qualification().id();
    let access = || {
        PEER.prepare(
            physical.peer,
            bytes,
            cell::AccessRequest::for_admitted(context, qualification, Rights::READ),
            Fast,
        )
        .unwrap()
    };
    let first = owner
        .nest()
        .prepare_project(mapping.mapping(), context, grant, Rights::READ)
        .unwrap();
    let extra = project(first, access()).unwrap();
    issue(Command::Advance(extra, ProjectionProgress::Active));
    unsafe { (ADDRESS as *mut u64).write_volatile(71) };
    issue(Command::Read(71));
    check_protect(
        owner,
        extra,
        physical,
        project_grant,
        admin,
        peer_table,
        context_supply,
    );
    context_authority::settle(owner.nest(), owner.id(), context_supply);
    let _context_sweep = revoker.revoke().unwrap();
    issue(Command::Advance(extra, ProjectionProgress::Removed));
    assert_eq!(
        owner.nest().observe_span(span).unwrap().phase,
        nest::SpanPhase::Open
    );
    unsafe { (ADDRESS as *mut u64).write_volatile(72) };
    assert_eq!(unsafe { (ADDRESS as *const u64).read_volatile() }, 72);
    let next = owner
        .nest()
        .prepare_project(mapping.mapping(), context, admin, Rights::READ)
        .unwrap();
    let extra = project(next, access()).unwrap();
    issue(Command::Advance(extra, ProjectionProgress::Active));
    issue(Command::Read(72));
    // A closed reservation blocks the pending Make. The accepted replacement
    // remains with the original view until that processor settles removal.
    let widening = owner
        .nest()
        .prepare_protect(extra, 1, Rights::READ_WRITE, admin)
        .unwrap();
    let replacement = writable(physical.peer, bytes, context, owner.qualification().id());
    issue(Command::Protect(widening, Some(replacement), Ok(2)));
    issue(Command::Advance(extra, ProjectionProgress::Pending));
    assert_eq!(
        unsafe { mapping::descriptor((peer_table.store, peer_table.id), ADDRESS) },
        0
    );
    let sweep = ancestor.revoke().unwrap();
    for _ in 0..32 {
        owner
            .nest()
            .advance_revoke(owner.id(), &sweep, Fast)
            .unwrap();
        if owner.nest().observe_span(span).unwrap().phase == nest::SpanPhase::Shutting
            && owner.nest().observe_projection(extra).unwrap().phase
                == nest::ProjectionPhase::Removing
        {
            break;
        }
    }
    assert_eq!(
        owner.nest().observe_span(span).unwrap().phase,
        nest::SpanPhase::Shutting
    );
    assert_eq!(
        owner.nest().observe_projection(extra).unwrap().phase,
        nest::ProjectionPhase::Removing
    );
    assert_eq!(
        unsafe { owner.advance_revoked_span(span, Fast) },
        Ok(Progress::Pending)
    );
    assert_eq!(
        owner.nest().observe_projection(inline),
        Err(nest::Error::Gone)
    );
    assert_eq!(
        unsafe { owner.advance_revoked_span(span, Fast) },
        Ok(Progress::Pending)
    );
    assert!(
        owner
            .nest()
            .mapping_at(owner.id(), address.into())
            .unwrap()
            .is_some()
    );
    issue(Command::Advance(extra, ProjectionProgress::Removed));
    assert_eq!(
        unsafe { owner.advance_revoked_span(span, Fast) },
        Ok(Progress::Retired)
    );
    assert_eq!(
        owner.nest().mapping_at(owner.id(), address.into()),
        Ok(None)
    );
    assert_eq!(
        unsafe { mapping::descriptor((peer_table.store, peer_table.id), ADDRESS) },
        0
    );
    limen_server::metal::platform::boot::treaty::write(
        "PASS cpu-protect revision=1 narrow=1 expand=1 wrong-operation=1 wrong-audience=1 wrong-range=1 stale=1 one-shot=1 reserved-revoke-after-break=1 primary-live=1\n",
    );
    grant.release().unwrap();
    leaf.release().unwrap();
    mapping::reserve_authority::child(supply, leaf.pend_id())
        .reclaim(Fast)
        .unwrap();
    root.release().unwrap();
    reserve_root(owner, supply, root.pend_id())
        .reclaim(Fast)
        .unwrap();
    limen_server::metal::platform::boot::treaty::write(
        "PASS reserved-dual context-only=1 original-span=1 ancestor-denied=1 independent-drain=1 span-retired=1\n",
    );
}

fn writable(
    physical: HoldingAccess<CellPermit>,
    bytes: ByteRange,
    context: nest::ContextId,
    qualification: nest::QualificationId,
) -> AccessId {
    PEER.prepare(
        physical,
        bytes,
        cell::AccessRequest::for_admitted(context, qualification, Rights::READ_WRITE),
        Fast,
    )
    .unwrap()
}

#[inline(never)]
fn check_protect(
    owner: &mut Custody<'_, '_>,
    extra: ProjectionId,
    physical: PhysicalGrants,
    project: HoldingAccess<nest::ContextPermit>,
    admin: HoldingAccess<nest::ContextPermit>,
    table: Node,
    context_supply: &'static PendPool<nest::ContextPermit>,
) {
    static PARENT: HoldingSlot<nest::ContextPermit> = HoldingSlot::new();
    static CHILD: HoldingSlot<nest::ContextPermit> = HoldingSlot::new();
    let (parent, revoke) = owner
        .nest()
        .derive_context(
            owner.id(),
            admin,
            context_supply,
            &PARENT,
            nest::ContextRights::only(nest::ContextOperation::Protect),
            Fast,
        )
        .unwrap();
    let (protect, _) = owner
        .nest()
        .derive_context(
            owner.id(),
            parent,
            context_supply,
            &CHILD,
            nest::ContextRights::only(nest::ContextOperation::Protect),
            Fast,
        )
        .unwrap();
    let denied = owner
        .nest()
        .prepare_protect(extra, 1, Rights::READ_WRITE, project)
        .unwrap();
    let widen = owner
        .nest()
        .prepare_protect(extra, 1, Rights::READ_WRITE, protect)
        .unwrap();
    let bytes = ByteRange::new(ByteOffset::new(0), ByteOffset::new(PAGE)).unwrap();
    let other = ByteRange::new(ByteOffset::new(PAGE), ByteOffset::new(2 * PAGE)).unwrap();
    let wrong = writable(
        physical.peer,
        other,
        extra.context(),
        owner.qualification().id(),
    );
    issue(Command::Protect(
        widen,
        Some(wrong),
        Err(nest::Error::Cell(cell::Error::Scope)),
    ));
    PEER.cancel(wrong, Fast).unwrap();
    let wrong = writable(
        physical.primary,
        bytes,
        owner.context(),
        owner.qualification().id(),
    );
    issue(Command::Protect(
        widen,
        Some(wrong),
        Err(nest::Error::Cell(cell::Error::Scope)),
    ));
    PEER.cancel(wrong, Fast).unwrap();
    let input = writable(
        physical.peer,
        bytes,
        extra.context(),
        owner.qualification().id(),
    );
    issue(Command::Protect(
        denied,
        Some(input),
        Err(nest::Error::Scope),
    ));
    assert_eq!(PEER.observe(), Ok(Some(input)));
    let original = owner.nest().observe_projection(extra).unwrap();
    issue(Command::Protect(widen, Some(input), Ok(2)));
    let accepted = owner.nest().observe_projection(extra).unwrap();
    assert_eq!(accepted.access, original.access);
    assert_eq!(accepted.target_access, Some(input));
    revoke.revoke().unwrap();
    issue(Command::Advance(extra, ProjectionProgress::Pending));
    let descriptor = || unsafe { mapping::descriptor((table.store, table.id), ADDRESS) };
    assert_eq!(descriptor(), 0);
    assert_eq!(unsafe { (ADDRESS as *const u64).read_volatile() }, 71);
    issue(Command::Advance(extra, ProjectionProgress::Active));
    issue(Command::Write(73));
    assert_eq!(unsafe { (ADDRESS as *const u64).read_volatile() }, 73);
    let wide = owner.nest().observe_projection(extra).unwrap();
    assert_eq!(
        (wide.revision, wide.rights, wide.access),
        (2, Rights::READ_WRITE, input)
    );
    let closed = owner
        .nest()
        .prepare_protect(extra, 2, Rights::READ, protect)
        .unwrap();
    issue(Command::Protect(
        closed,
        None,
        Err(nest::Error::Pend(pend::Error::Revoked)),
    ));
    let narrow = owner
        .nest()
        .prepare_protect(extra, 2, Rights::READ, admin)
        .unwrap();
    issue(Command::Protect(narrow, None, Ok(3)));
    issue(Command::Advance(extra, ProjectionProgress::Pending));
    assert_eq!(descriptor(), 0);
    issue(Command::Advance(extra, ProjectionProgress::Active));
    issue(Command::Read(73));
    let narrow_view = owner.nest().observe_projection(extra).unwrap();
    assert_eq!(
        (narrow_view.revision, narrow_view.rights, narrow_view.access),
        (3, Rights::READ, input)
    );
    issue(Command::Protect(narrow, None, Err(nest::Error::State)));
    protect.release().unwrap();
    parent.release().unwrap();
}

pub(super) fn reject_closed_context(request: nest::ProtectRequest, input: AccessId) {
    issue(Command::Protect(
        request,
        Some(input),
        Err(nest::Error::Shut),
    ));
    PEER.cancel(input, Fast).unwrap();
    limen_server::metal::platform::boot::treaty::write(
        "PASS cpu-protect-close accepted-unit-ended=1 change-denied=1 preparation-returned=1\n",
    );
}

// The delegate closes an already accepted protection. The processor can find
// and discharge it even if that delegate disappears before native removal.
#[inline(never)]
fn check_unproject(
    owner: &mut Custody<'_, '_>,
    id: ProjectionId,
    project: HoldingAccess<nest::ContextPermit>,
    admin: HoldingAccess<nest::ContextPermit>,
    context_supply: &'static PendPool<nest::ContextPermit>,
) {
    static PARENT: HoldingSlot<nest::ContextPermit> = HoldingSlot::new();
    static CHILD: HoldingSlot<nest::ContextPermit> = HoldingSlot::new();
    static DUTY: HoldingSlot<nest::ContextPermit> = HoldingSlot::new();
    let (parent, revoke) = owner
        .nest()
        .derive_context(
            owner.id(),
            admin,
            context_supply,
            &PARENT,
            nest::ContextRights::only(nest::ContextOperation::Unproject),
            Fast,
        )
        .unwrap();
    let (child, _) = owner
        .nest()
        .derive_context(
            owner.id(),
            parent,
            context_supply,
            &CHILD,
            nest::ContextRights::only(nest::ContextOperation::Unproject),
            Fast,
        )
        .unwrap();
    let (delegate, release) = owner
        .nest()
        .derive_context(
            owner.id(),
            admin,
            context_supply,
            &DUTY,
            nest::ContextRights::only(nest::ContextOperation::Unproject),
            Fast,
        )
        .unwrap();
    let change = owner
        .nest()
        .prepare_protect(id, 2, Rights::READ, admin)
        .unwrap();
    issue(Command::Protect(change, None, Ok(3)));
    issue(Command::Advance(id, ProjectionProgress::Pending));
    assert_eq!(
        owner.nest().unproject_authorized(id, 2, project, Fast),
        Err(nest::Error::Scope)
    );
    revoke.revoke().unwrap();
    assert_eq!(
        owner.nest().unproject_authorized(id, 2, child, Fast),
        Err(nest::Error::Pend(pend::Error::Revoked))
    );
    assert_eq!(
        owner.nest().unproject_authorized(id, 3, delegate, Fast),
        Err(nest::Error::State)
    );
    let old = owner.nest().observe_projection(id).unwrap();
    assert_eq!(old.phase, nest::ProjectionPhase::Protecting);
    assert_eq!(old.target, Some((3, Rights::READ)));
    owner
        .nest()
        .unproject_authorized(id, 2, delegate, Fast)
        .unwrap();
    release.revoke().unwrap();
    delegate.release().unwrap();
    child.release().unwrap();
    parent.release().unwrap();
    let original = owner
        .nest()
        .next_mapping_projection(id.mapping(), None)
        .unwrap()
        .unwrap();
    assert_eq!(original, id);
    let removing = owner.nest().observe_projection(original).unwrap();
    assert_eq!(removing.phase, nest::ProjectionPhase::Removing);
    assert_eq!((removing.access, removing.target), (old.access, old.target));
}
