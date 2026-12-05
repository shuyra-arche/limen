//! A shared ordinary Mapping with independently authorized CPU and PCI EDU accesses.
use super::*;
use limen_server::basis::nest::{ContextClose, ContextPublication};
use limen_server::cross::mapping::external;
use limen_server::cross::mapping::internal::Custody;
use limen_server::metal::{
    memory::access::treaty::command::Direction, sync::treaty::TurnAcquireError,
};
#[path = "device_group.rs"]
mod group;
#[path = "shared_device.rs"]
mod shared_device;
use limen_server::{
    basis::{
        cell::{self, AccessPreparation, AccessRequest, AccessStorage, CellOrigin, Rights},
        nest::{MappingRetirement, Placement, ProjectionProgress},
    },
    metal::memory::mmu::{
        external::iommu::{table::Root, translation::Sv39},
        table::{TableBranch, TableStore},
    },
};
use limen_treaty::model::{ByteOffset, ByteRange};

const ADDRESS: u64 = PEND_BASE + 3 * PAGE;
type Table = TableStore<CellPage, Sv39>;
type Link = TableBranch<CellPage, Sv39>;
static mut NODES: [MaybeUninit<Table>; 9] = [const { MaybeUninit::uninit() }; 9];
static mut LINKS: [[Link; 1]; 9] = [const { [Link::EMPTY] }; 9];
static BUILD: [AllocationConstruction; 9] = [const { AllocationConstruction::new() }; 9];
static CELLS: [CellSlot; 9] = [const { CellSlot::for_table() }; 9];

pub(super) fn empty_path(
    tree: &Tree<'_>,
    format: Sv39,
    offset: usize,
) -> (Root<CellPage, Sv39>, *const u64) {
    let pages = [0, 1, 2].map(|level| {
        let slot = offset + level;
        let page = tree.table_page(TABLE_SLOTS + slot, &BUILD[slot]);
        let storage = unsafe { &mut *(&raw mut NODES).cast::<MaybeUninit<Table>>().add(slot) };
        let links = unsafe { &mut *(&raw mut LINKS).cast::<[Link; 1]>().add(slot) };
        let store = storage
            .write(Table::for_level(format, level, &mut links[..usize::from(level != 0)]).unwrap());
        let id = publish_table_cell(store, &CELLS[slot], tree.handle, page, Fast)
            .ok()
            .unwrap();
        store.prepare(id, Fast).unwrap();
        store.accept(id, Fast).unwrap();
        store.initialize(id, Fast).unwrap();
        (&*store, id)
    });
    let [(leaf, l), (middle, m), (root, r)] = pages;
    let index = |shift: u32| ((ADDRESS >> shift) & 511) as usize;
    middle.link_child(m, index(21), leaf, l, Fast).unwrap();
    root.link_child(r, index(30), middle, m, Fast).unwrap();
    let pte = (leaf.material(l).unwrap().1.start().get() as *const u64).wrapping_add(index(12));
    (Root::prepare(root, r, Fast).unwrap(), pte)
}

#[inline(never)]
fn third_view(
    owner: &mut Custody<'_, '_>,
    tree: &Tree<'_>,
    format: Sv39,
    mapping: nest::ProjectionId,
    construction: &'static CellOrigin,
    bytes: ByteRange,
    cell: cell::CellId,
    source: &'static external::RequesterSlot,
) -> (
    external::Custody,
    pend::HoldingAccess<nest::ContextPermit>,
    nest::ProjectionId,
    *const u64,
) {
    static ADMIN: DirectSlot<nest::ContextPermit> = DirectSlot::new();
    static ACCESS: AccessPreparation = AccessPreparation::new();
    let (root, pte) = empty_path(tree, format, 3);
    let (mut native, admin, _) = unsafe {
        external::attach_owned(
            owner,
            root,
            {
                static CLOSE: ContextClose = ContextClose::new();
                ContextPublication::new(&ADMIN, &CLOSE)
            },
            nest::ContextRights::new(&[
                nest::ContextOperation::Inspect,
                nest::ContextOperation::Shut,
                nest::ContextOperation::Project,
                nest::ContextOperation::Unproject,
                nest::ContextOperation::Associate,
            ])
            .unwrap(),
            Fast,
        )
    }
    .ok()
    .unwrap();
    let context = native.context();
    let access = construction
        .prepare(
            cell,
            bytes,
            AccessRequest::for_requester(context, source.id(), Rights::READ),
            &ACCESS,
            Fast,
        )
        .unwrap();
    let id = native
        .project(
            mapping.mapping(),
            context,
            admin,
            source,
            &ACCESS,
            access,
            Fast,
        )
        .unwrap();
    assert_eq!(
        native.advance_projection(id, Fast),
        Ok(ProjectionProgress::Active)
    );
    (native, admin, id, pte)
}

pub(super) fn check(
    nest: &Nest,
    owner: &mut Custody<'_, '_>,
    tree: &Tree<'_>,
    format: Sv39,
    source: &'static external::RequesterSlot,
    prior: nest::RequesterSlotId,
    check_group_expansion: impl FnOnce(),
) {
    static ADMIN: DirectSlot<nest::ContextPermit> = DirectSlot::new();
    static PROJECT: DirectSlot<nest::ContextPermit> = DirectSlot::new();
    static SOURCE: CellOrigin = CellOrigin::new();
    static SPEND: InitialSpend = InitialSpend::for_cells();
    static ALLOCATION: AllocationConstruction = AllocationConstruction::new();
    static PRIMARY: AccessPreparation = AccessPreparation::new();
    static DEVICE: AccessPreparation = AccessPreparation::new();
    static mut ACCESSES: AccessStorage<4> = AccessStorage::new();
    static mut SLOT: MaybeUninit<CellSlot> = MaybeUninit::uninit();
    static RECEIPT: MappingRetirement = MappingRetirement::new();
    static FIRST_REMOVAL: nest::ProjectionRetirement = nest::ProjectionRetirement::new();
    let before = tree.allowance.balance().unwrap();
    let (root, pte) = empty_path(tree, format, 0);
    let (mut native, admin, _) = unsafe {
        external::attach_owned(
            owner,
            root,
            {
                static CLOSE: ContextClose = ContextClose::new();
                ContextPublication::new(&ADMIN, &CLOSE)
            },
            nest::ContextRights::new(&[
                nest::ContextOperation::Inspect,
                nest::ContextOperation::Shut,
                nest::ContextOperation::Project,
                nest::ContextOperation::Unproject,
                nest::ContextOperation::Associate,
            ])
            .unwrap(),
            Fast,
        )
    }
    .ok()
    .unwrap();
    let context = native.context();
    let (grant, revoke) = owner
        .nest()
        .derive_context(
            owner.id(),
            admin,
            &PROJECT,
            nest::ContextRights::only(nest::ContextOperation::Project),
            Fast,
        )
        .unwrap();
    let start = BASE + (PAGES as u64 - 2) * PAGE;
    let range = extent(start, start + 2 * PAGE);
    let slot = unsafe {
        (&mut *(&raw mut SLOT)).write(CellSlot::for_ordinary(&mut *(&raw mut ACCESSES)).unwrap())
    };
    shared_device::check(owner, &mut native, tree, slot, range, source, admin, pte);
    let (cell, allocation) = unsafe {
        mapping::publish_data(
            tree.allowance,
            range,
            mapped,
            slot,
            &SPEND,
            &ALLOCATION,
            &SOURCE,
        )
    };
    let bytes = ByteRange::new(ByteOffset::new(PAGE), ByteOffset::new(2 * PAGE)).unwrap();
    let other = ByteRange::new(ByteOffset::new(0), ByteOffset::new(PAGE)).unwrap();
    let va = InternalAddress::new(ADDRESS);
    let prepare = |bytes, request| SOURCE.prepare(cell, bytes, request, &DEVICE, Fast).unwrap();
    let device_access = |id| AccessRequest::for_requester(context, id, Rights::READ);
    let wrong_cpu = prepare(bytes, device_access(source.id()));
    assert_eq!(
        unsafe { owner.map(Placement::Standalone, va, &DEVICE, wrong_cpu, Fast) },
        Err(nest::Error::Cell(cell::Error::Scope))
    );
    DEVICE.cancel(wrong_cpu, Fast).unwrap();
    {
        // This native provider accepts one base page per leaf effect. Rejecting
        // a wider logical Mapping must return its prepaid effect position while
        // preserving the caller's original Cell preparation for cancellation.
        let full = ByteRange::new(ByteOffset::new(0), ByteOffset::new(2 * PAGE)).unwrap();
        let primary = SOURCE
            .prepare(
                cell,
                full,
                AccessRequest::for_admitted(
                    owner.context(),
                    owner.qualification().id(),
                    Rights::READ_WRITE,
                ),
                &PRIMARY,
                Fast,
            )
            .unwrap();
        let wide = unsafe {
            owner.map(
                Placement::Standalone,
                InternalAddress::new(ADDRESS - PAGE),
                &PRIMARY,
                primary,
                Fast,
            )
        }
        .unwrap();
        let access = prepare(full, device_access(source.id()));
        for _ in 0..2 {
            assert_eq!(
                native.project(
                    wide.mapping(),
                    context,
                    grant,
                    source,
                    &DEVICE,
                    access,
                    Fast,
                ),
                Err(nest::Error::Table(TableError::Layout)),
                "rejected native preparation must return its effect position"
            );
            assert_eq!(DEVICE.observe(), Ok(Some(access)));
            assert_eq!(unsafe { pte.sub(1).read_volatile() }, 0);
            assert_eq!(unsafe { pte.read_volatile() }, 0);
        }
        DEVICE.cancel(access, Fast).unwrap();
        nest.begin_unmap(wide.mapping()).unwrap();
        let mut removed = false;
        for _ in 0..16 {
            if unsafe { owner.advance_projection(wide, Fast) }.unwrap()
                == ProjectionProgress::Removed
            {
                removed = true;
                break;
            }
        }
        assert!(removed, "uninstalled original wide Mapping must settle");
    }
    let primary = SOURCE
        .prepare(
            cell,
            bytes,
            AccessRequest::for_admitted(
                owner.context(),
                owner.qualification().id(),
                Rights::READ_WRITE,
            ),
            &PRIMARY,
            Fast,
        )
        .unwrap();
    let mapping = unsafe { owner.map(Placement::Standalone, va, &PRIMARY, primary, Fast) }.unwrap();
    let inline = mapping;
    assert_eq!(
        unsafe { owner.advance_projection(inline, Fast) },
        Ok(ProjectionProgress::Active)
    );
    let wrong_audience = nest::Error::Cell(cell::Error::Scope);
    for (range, request, expected) in [
        (
            bytes,
            AccessRequest::for_admitted(context, owner.qualification().id(), Rights::READ),
            wrong_audience,
        ),
        (bytes, device_access(prior), wrong_audience),
        (other, device_access(source.id()), nest::Error::Scope),
    ] {
        let access = prepare(range, request);
        assert_eq!(
            native.project(
                mapping.mapping(),
                context,
                grant,
                source,
                &DEVICE,
                access,
                Fast
            ),
            Err(expected)
        );
        assert_eq!(DEVICE.observe(), Ok(Some(access)));
        DEVICE.cancel(access, Fast).unwrap();
        assert_eq!(unsafe { pte.read_volatile() }, 0);
    }
    let project = |native: &mut external::Custody, permit, rights| {
        let access = prepare(
            bytes,
            AccessRequest::for_requester(context, source.id(), rights),
        );
        native
            .project(
                mapping.mapping(),
                context,
                permit,
                source,
                &DEVICE,
                access,
                Fast,
            )
            .unwrap()
    };
    let first = project(&mut native, grant, Rights::READ);
    let original = nest.observe_projection(first).unwrap();
    owner
        .nest()
        .observe_projection_retirement(first, original.revision, &FIRST_REMOVAL, Fast)
        .unwrap();
    // Reusing the issuer's receiver cannot change an already accepted grant.
    let unrelated = prepare(bytes, device_access(prior));
    assert_eq!(native.projection_requester(first), Ok(source.id()));
    assert_eq!(
        native.advance_projection(first, Fast),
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
        Ok(Some(first))
    );
    assert_eq!(
        owner
            .nest()
            .next_mapping_projection(mapping.mapping(), Some(first)),
        Ok(None)
    );
    let (mut other_custody, other_admin, third, other_pte) =
        third_view(owner, tree, format, mapping, &SOURCE, bytes, cell, source);
    let other = other_custody.context();
    assert_eq!(
        owner.nest().mapping_projection_counts(mapping.mapping()),
        Ok((3, 3))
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
        Ok(Some(third))
    );
    assert_eq!(
        owner
            .nest()
            .next_mapping_projection(mapping.mapping(), Some(third)),
        Ok(Some(first))
    );
    assert_eq!(
        owner
            .nest()
            .next_mapping_projection(mapping.mapping(), Some(first)),
        Ok(None)
    );
    let entry = unsafe { pte.read_volatile() };
    assert_eq!((entry >> 10) << 12, start + PAGE);
    assert_eq!(entry & 15, 3);
    assert_eq!(
        native.bind_requester(context, admin, source, 3, Fast),
        Err(nest::Error::State)
    );
    let first_duty = native.prepay_requester_exclusion(first, source).unwrap();
    let third_duty = other_custody
        .prepay_requester_exclusion(third, source)
        .unwrap();
    assert_eq!(first_duty.range, third_duty.range);
    assert_eq!(nest.exclusion_at(owner.id(), 1), Ok(Some(third_duty)));
    assert_eq!(
        native.prepay_requester_exclusion(first, source),
        Err(nest::Error::Busy)
    );
    const TAG: u32 = 0x1cfe_a941;
    let word = ADDRESS as *mut u32;
    unsafe { word.write_volatile(TAG) };
    let read = arm(&mut native, first, admin, source);
    assert_eq!(DEVICE.observe(), Ok(Some(unrelated)));
    DEVICE.cancel(unrelated, Fast).unwrap();
    let size = ByteLength::new(4);
    use Direction::{ReadMemory, WriteMemory};
    assert_eq!(
        unsafe { native.submit_command(read, source, size, WriteMemory, Fast) },
        Err(nest::Error::Scope)
    );
    assert_eq!(
        unsafe { native.submit_command(read, source, ByteLength::new(PAGE + 1), ReadMemory, Fast) },
        Err(nest::Error::Scope)
    );
    use core::sync::atomic::Ordering;
    use external::RequesterMembers::{Both, Peer};
    assert_eq!(
        unsafe { native.submit_group_command(read, source, size, WriteMemory, Both, Fast) },
        Err(nest::Error::Scope)
    );
    let old_peer = source.observe_pair(read).unwrap().peer.unwrap();
    let limen_server::metal::memory::mmu::external::usage::controller::RequesterBinding::Riscv(
        read_binding,
    ) = read.binding;
    let primary_route = read_binding.context();
    assert_eq!(primary_route.device, 0x30);
    assert_eq!(old_peer.context().device, 0x38);
    assert_eq!(old_peer.context().root, primary_route.root);
    assert_eq!(old_peer.context().pscid, primary_route.pscid);
    device::REVOKE_AT_ISSUE
        .acquire(|slot| *slot = Some(revoke))
        .unwrap();
    device::PEER_HOLD_DRAIN.store(true, Ordering::Release);
    unsafe { native.submit_group_command(read, source, size, ReadMemory, Both, Fast) }.unwrap();
    assert_eq!(
        source.observe_pair(read).map(|v| v.pending),
        Ok([true, true])
    );
    assert_eq!(
        unsafe { native.submit_command(read, source, size, ReadMemory, Fast) },
        Err(nest::Error::Shut)
    );
    assert!(
        device::REVOKE_AT_ISSUE
            .acquire(|slot| slot.is_none())
            .unwrap()
    );
    grant.release().unwrap();
    assert_eq!(unsafe { pte.read_volatile() }, entry);
    assert_eq!(group::recover(nest, &mut native, context, source), old_peer);
    smp::with_projection_retirement_held(&FIRST_REMOVAL, first, || {
        assert_eq!(
            native.advance_projection(first, Fast),
            Err(nest::Error::Acquire(TurnAcquireError::Busy))
        );
        assert_eq!(unsafe { pte.read_volatile() }, 0);
        let pending = nest.observe_projection(first).unwrap();
        assert_eq!(pending.phase, nest::ProjectionPhase::Removing);
        assert_eq!(pending.access, original.access);
        assert_eq!(
            nest.mapping_projection_counts(mapping.mapping()),
            Ok((2, 3))
        );
    });
    assert_eq!(FIRST_REMOVAL.observe(first), Ok(None));
    assert_eq!(
        native.advance_projection(first, Fast),
        Ok(ProjectionProgress::Removed)
    );
    assert_eq!(
        nest.mapping_projection_counts(mapping.mapping()),
        Ok((2, 2))
    );
    let receipt = FIRST_REMOVAL.observe(first).unwrap().unwrap();
    assert_eq!(receipt.projection, first);
    assert_eq!(receipt.observed_revision, original.revision);
    assert_eq!(receipt.access, original.access);
    assert_eq!(
        native.advance_projection(first, Fast),
        Err(nest::Error::Gone)
    );
    assert_eq!(FIRST_REMOVAL.observe(first), Ok(Some(receipt)));
    FIRST_REMOVAL.acknowledge(receipt).unwrap();
    assert_eq!(unsafe { pte.read_volatile() }, 0);
    unsafe {
        (ADDRESS as *mut u64).write_volatile(0xfedc);
    }
    assert_eq!(
        unsafe { ((start + PAGE) as *const u64).read_volatile() },
        0xfedc
    );
    assert_eq!(
        owner
            .nest()
            .next_mapping_projection(mapping.mapping(), Some(first)),
        Err(nest::Error::Gone)
    );
    assert_eq!(
        owner
            .nest()
            .next_mapping_projection(mapping.mapping(), Some(third)),
        Ok(None)
    );
    nest.settle_requester_exclusion(first_duty, source).unwrap();
    assert_eq!(nest.exclusion_at(owner.id(), 0), Ok(None));
    assert_eq!(nest.exclusion_at(owner.id(), 1), Ok(Some(third_duty)));
    let denied = prepare(bytes, device_access(source.id()));
    assert_eq!(
        native.project(
            mapping.mapping(),
            context,
            admin,
            source,
            &DEVICE,
            denied,
            Fast
        ),
        Err(nest::Error::Conflict)
    );
    DEVICE.cancel(denied, Fast).unwrap();
    assert_eq!(
        nest.settle_requester_exclusion(first_duty, source),
        Err(nest::Error::Gone)
    );
    assert_eq!(unsafe { other_pte.read_volatile() }, entry);
    assert_eq!(
        owner.nest().mapping_projection_counts(mapping.mapping()),
        Ok((2, 2))
    );
    owner.nest().unproject(third, 1).unwrap();
    assert_eq!(
        owner.nest().mapping_projection_counts(mapping.mapping()),
        Ok((1, 2))
    );
    assert_eq!(
        other_custody.advance_projection(third, Fast),
        Ok(ProjectionProgress::Removed)
    );
    assert_eq!(unsafe { other_pte.read_volatile() }, 0);
    nest.settle_requester_exclusion(third_duty, source).unwrap();
    owner.nest().shut_context(other).unwrap();
    for _ in 0..64 {
        if other_custody
            .advance_context_retirement(other, Fast)
            .unwrap()
            == Progress::Retired
        {
            break;
        }
    }
    assert_eq!(nest.observe_context(other), Err(nest::Error::Gone));
    other_admin.release().unwrap();
    // The independently stopped peer writes back its own EDU data. The primary
    // will do the same under a fresh reservation after this projection retires.
    let witness = project(&mut native, admin, Rights::READ_WRITE);
    assert_eq!(
        native.advance_projection(witness, Fast),
        Ok(ProjectionProgress::Active)
    );
    static SUCCESSOR: DirectSlot<nest::ContextPermit> = DirectSlot::new();
    let (successor, _) = owner
        .nest()
        .derive_context(
            owner.id(),
            admin,
            &SUCCESSOR,
            nest::ContextRights::only(nest::ContextOperation::Associate),
            Fast,
        )
        .unwrap();
    static CLOSING: DirectSlot<nest::ContextPermit> = DirectSlot::new();
    let (closing, stop) = owner
        .nest()
        .derive_context(
            owner.id(),
            admin,
            &CLOSING,
            nest::ContextRights::only(nest::ContextOperation::Associate),
            Fast,
        )
        .unwrap();
    let denied = arm(&mut native, witness, closing, source);
    device::REVOKE_IN_PREFLIGHT
        .acquire(|slot| *slot = Some(stop))
        .unwrap();
    assert_eq!(
        unsafe { native.submit_group_command(denied, source, size, ReadMemory, Both, Fast) },
        Err(nest::Error::Pend(pend::Error::Revoked))
    );
    assert_eq!(source.observe_pair(denied).unwrap().pending, [false, false]);
    returned(&mut native, denied, source);
    closing.release().unwrap();

    const PARTIAL_TAG: u32 = 0x5d3e_b187;
    unsafe { word.write_volatile(PARTIAL_TAG) };
    let partial = arm(&mut native, witness, successor, source);
    device::LOSE_SUBMIT_ACK.store(true, Ordering::Release);
    assert_eq!(
        unsafe { native.submit_group_command(partial, source, size, ReadMemory, Both, Fast) },
        Err(nest::Error::State)
    );
    assert_eq!(source.observe_pair(partial).unwrap().pending, [true, false]);
    returned(&mut native, partial, source);
    let next = arm(&mut native, witness, successor, source);
    successor.release().unwrap();
    let next_peer = source.observe_pair(next).unwrap().peer.unwrap();
    assert_ne!(next_peer, old_peer);
    assert_eq!(next_peer.context(), old_peer.context());
    assert_ne!(next, read);
    let limen_server::metal::memory::mmu::external::usage::controller::RequesterBinding::Riscv(
        next_binding,
    ) = next.binding;
    assert_eq!(next_binding.context(), read_binding.context());
    assert_eq!(
        source.observe_pair(read).map(|v| v.pending),
        Err(nest::Error::Gone)
    );
    unsafe { word.write_volatile(0) };
    unsafe { native.submit_group_command(next, source, size, WriteMemory, Peer, Fast) }.unwrap();
    assert_eq!(
        source.observe_pair(next).map(|v| v.pending),
        Ok([false, true])
    );
    returned(&mut native, next, source);
    assert_eq!(unsafe { word.read_volatile() }, TAG);
    owner.nest().unproject(witness, 1).unwrap();
    assert_eq!(
        native.advance_projection(witness, Fast),
        Ok(ProjectionProgress::Removed)
    );
    let stale = source.reserve(context).unwrap();
    source.cancel_reservation(stale).unwrap();
    let reserved = source.reserve(context).unwrap();
    assert_ne!(stale, reserved);
    static mut MEMBERS: core::mem::MaybeUninit<[nest::AssociationId; 2]> =
        core::mem::MaybeUninit::uninit();
    // Exclusive, once-run guest owns and freezes this storage before issuance.
    let members = unsafe { (&mut *(&raw mut MEMBERS)).write([stale, reserved]) };
    let closed = AccessRequest::for_reservations(
        context,
        source.qualification().id(),
        members,
        Rights::READ_WRITE,
    )
    .unwrap();
    let selected = AccessRequest::for_reservations(
        context,
        source.qualification().id(),
        &members[1..],
        Rights::READ_WRITE,
    )
    .unwrap();
    let qualified = AccessRequest::for_qualified_requesters(
        context,
        source.qualification().id(),
        Rights::READ_WRITE,
    );
    let foreign =
        AccessRequest::for_qualified_requesters(context, prior.qualification(), Rights::READ_WRITE);
    assert!(qualified.narrow(foreign).is_err());
    assert!(foreign.narrow(selected).is_err());
    assert_eq!(
        AccessRequest::for_reservations(
            context,
            prior.qualification(),
            members,
            Rights::READ_WRITE
        ),
        Err(cell::Error::Scope)
    );
    let foreign_access = prepare(bytes, foreign);
    assert_eq!(
        native.project_reserved(
            mapping.mapping(),
            context,
            admin,
            source,
            reserved,
            &DEVICE,
            foreign_access,
            Fast,
        ),
        Err(wrong_audience)
    );
    assert_eq!(DEVICE.observe(), Ok(Some(foreign_access)));
    assert_eq!(unsafe { pte.read_volatile() }, 0);
    DEVICE.cancel(foreign_access, Fast).unwrap();
    assert!(selected.narrow(closed).is_err());
    assert!(closed.narrow(qualified).is_err());
    let full = ByteRange::new(ByteOffset::new(0), ByteOffset::new(2 * PAGE)).unwrap();
    let original_grant = SOURCE.grant(cell, full, qualified, Fast).unwrap();
    let frozen = original_grant.narrow(bytes, closed).unwrap();
    assert!(frozen.narrow(full, selected).is_err());
    assert!(frozen.narrow(bytes, qualified).is_err());
    assert!(frozen.narrow(bytes, Rights::READ.into()).is_err());
    let child = frozen.narrow(bytes, selected).unwrap();
    let access = child.prepare(&DEVICE, Fast).unwrap();
    assert_eq!(
        native.project_reserved(
            mapping.mapping(),
            context,
            admin,
            source,
            stale,
            &DEVICE,
            access,
            Fast
        ),
        Err(nest::Error::Gone)
    );
    assert_eq!(
        native.project(
            mapping.mapping(),
            context,
            admin,
            source,
            &DEVICE,
            access,
            Fast
        ),
        Err(wrong_audience)
    );
    assert_eq!(DEVICE.observe(), Ok(Some(access)));
    assert_eq!(unsafe { pte.read_volatile() }, 0);
    let second = native
        .project_reserved(
            mapping.mapping(),
            context,
            admin,
            source,
            reserved,
            &DEVICE,
            access,
            Fast,
        )
        .unwrap();
    assert_ne!(first, second);
    assert_eq!(
        native.advance_projection(first, Fast),
        Err(nest::Error::Gone)
    );
    owner
        .nest()
        .observe_retirement(mapping.mapping(), &RECEIPT, Fast)
        .unwrap();
    unsafe { word.write_volatile(0) };
    assert_eq!(
        native.bind_reserved_requester(second, admin, source, stale, 3, Fast),
        Err(nest::Error::Gone)
    );
    let duty = native.prepay_requester_exclusion(second, source).unwrap();
    assert_eq!(nest.exclusion_at(owner.id(), 0), Ok(Some(duty)));
    assert_eq!(
        nest.settle_requester_exclusion(duty, source),
        Err(nest::Error::Busy)
    );
    let binding = native
        .bind_reserved_requester(second, admin, source, reserved, 3, Fast)
        .unwrap();
    assert_eq!(binding.id(), reserved);
    let write = installed(&mut native, binding, source);
    assert_eq!(
        unsafe { native.submit_command(read, source, size, WriteMemory, Fast) },
        Err(nest::Error::Gone)
    );
    device::LOSE_SUBMIT_ACK.store(true, Ordering::Release);
    device::HOLD_DRAIN.store(true, Ordering::Release);
    assert_eq!(
        unsafe { native.submit_command(write, source, size, WriteMemory, Fast) },
        Err(nest::Error::State)
    );
    assert_eq!(source.association(), Ok(Some(write)));
    assert_eq!(
        source.observe_pair(write).map(|v| v.pending),
        Ok([true, false])
    );
    assert_eq!(
        unsafe { native.submit_command(write, source, size, WriteMemory, Fast) },
        Err(nest::Error::Shut)
    );
    source.qualification().close().unwrap();
    assert_eq!(source.reserve(context), Err(nest::Error::Shut));
    check_group_expansion();
    assert_eq!(source.reserve(context), Err(nest::Error::Shut));
    owner.nest().unproject(inline, 1).unwrap();
    assert_eq!(
        unsafe { owner.advance_projection(inline, Fast) },
        Ok(ProjectionProgress::Removed)
    );
    assert_eq!(RECEIPT.observe(mapping.mapping()), Ok(None));
    assert_ne!(unsafe { pte.read_volatile() }, 0);
    nest.shut_context_authorized(admin, Fast).unwrap();
    admin.release().unwrap();
    assert_eq!(
        native.advance_context_retirement(context, Fast),
        Ok(Progress::Pending)
    );
    assert_eq!(RECEIPT.observe(mapping.mapping()), Ok(None));
    for _ in 0..3 {
        assert_eq!(
            native.advance_requester(write, source, Fast),
            Ok(external::RequesterProgress::Pending)
        );
        assert_eq!(
            native.advance_projection(second, Fast),
            Ok(ProjectionProgress::Pending)
        );
        assert_eq!(RECEIPT.observe(mapping.mapping()), Ok(None));
        assert_ne!(unsafe { pte.read_volatile() }, 0);
    }
    device::HOLD_DRAIN.store(false, Ordering::Release);
    returned(&mut native, write, source);
    assert_eq!(
        unsafe { ((start + PAGE) as *const u32).read_volatile() },
        PARTIAL_TAG
    );

    limen_server::metal::platform::boot::treaty::write(
        "PASS nest-requester-group sources=2 concurrent-reads=2 rediscovered=1 successor-grant=1 independent-drain=1 original-peer-readback=1 original-primary-readback=1 retained-exclusion=1 tag-reuse=1\n",
    );
    for _ in 0..32 {
        if native.advance_context_retirement(context, Fast).unwrap() == Progress::Retired {
            break;
        }
    }
    assert_eq!(nest.observe_context(context), Err(nest::Error::Gone));
    RECEIPT
        .acknowledge(RECEIPT.observe(mapping.mapping()).unwrap().unwrap())
        .unwrap();
    assert_eq!(owner.nest().mapping_at(owner.id(), va.into()), Ok(None));
    SOURCE.shut(cell, Fast).unwrap();
    assert_eq!(child.prepare(&DEVICE, Fast), Err(cell::Error::Shut));
    SOURCE.release_grant(cell).unwrap();
    let mut material = None;
    unsafe { SOURCE.retire(cell, &mut material, Fast) }.unwrap();
    let mut receipt = None;
    unsafe { material.unwrap().begin_return(&mut receipt) }
        .ok()
        .unwrap();
    let receipt = receipt.unwrap();
    assert_eq!(receipt.finish(Fast).unwrap().allocation, allocation);
    receipt.acknowledge().unwrap();
    assert_eq!(nest.exclusion_at(owner.id(), 0), Ok(Some(duty)));
    // A logical reservation may coexist with the old native exclusion.
    // Table supply / new effects must still honor that exact exclusion.
    let reused = owner.reserve_span(duty.range).unwrap();
    assert_eq!(
        owner.missing_table(Placement::Reserved(reused), va, Fast),
        Err(nest::Error::Conflict)
    );
    // Reallocate the returned bytes under a fresh Cell identity. The old
    // exclusion must still block the actual Map, not just the table query.
    static REOPEN_SOURCE: CellOrigin = CellOrigin::new();
    static REOPEN_SPEND: InitialSpend = InitialSpend::for_cells();
    static REOPEN_ALLOCATION: AllocationConstruction = AllocationConstruction::new();
    static REOPEN_ACCESS: AccessPreparation = AccessPreparation::new();
    static mut REOPEN_ACCESSES: AccessStorage<1> = AccessStorage::new();
    static mut REOPEN_SLOT: MaybeUninit<CellSlot> = MaybeUninit::uninit();
    let reopened = unsafe {
        (&mut *(&raw mut REOPEN_SLOT))
            .write(CellSlot::for_ordinary(&mut *(&raw mut REOPEN_ACCESSES)).unwrap())
    };
    let (next_cell, next_allocation) = unsafe {
        mapping::publish_data(
            tree.allowance,
            extent(start, start + 2 * PAGE),
            mapped,
            reopened,
            &REOPEN_SPEND,
            &REOPEN_ALLOCATION,
            &REOPEN_SOURCE,
        )
    };
    assert_ne!(cell, next_cell);
    let access = REOPEN_SOURCE
        .prepare(
            next_cell,
            bytes,
            AccessRequest::for_admitted(
                owner.context(),
                owner.qualification().id(),
                Rights::READ_WRITE,
            ),
            &REOPEN_ACCESS,
            Fast,
        )
        .unwrap();
    assert_eq!(
        unsafe {
            owner.map(
                Placement::Reserved(reused),
                va,
                &REOPEN_ACCESS,
                access,
                Fast,
            )
        },
        Err(nest::Error::Conflict)
    );
    assert_eq!(REOPEN_ACCESS.observe(), Ok(Some(access)));
    nest.settle_requester_exclusion(duty, source).unwrap();
    assert!(
        owner
            .missing_table(Placement::Reserved(reused), va, Fast)
            .is_ok()
    );
    let next = unsafe {
        owner.map(
            Placement::Reserved(reused),
            va,
            &REOPEN_ACCESS,
            access,
            Fast,
        )
    }
    .unwrap();
    assert_eq!(
        unsafe { owner.advance_projection(next, Fast) },
        Ok(ProjectionProgress::Active)
    );
    assert_eq!(
        nest.settle_requester_exclusion(duty, source),
        Err(nest::Error::Gone)
    );
    assert_eq!(
        owner
            .nest()
            .mapping_at(owner.id(), va.into())
            .unwrap()
            .unwrap()
            .id,
        next.mapping()
    );
    owner.nest().begin_unmap(next.mapping()).unwrap();
    assert_eq!(
        unsafe { owner.advance_projection(next, Fast) },
        Ok(ProjectionProgress::Removed)
    );
    REOPEN_SOURCE.shut(next_cell, Fast).unwrap();
    REOPEN_SOURCE.release_grant(next_cell).unwrap();
    let mut material = None;
    unsafe { REOPEN_SOURCE.retire(next_cell, &mut material, Fast) }.unwrap();
    let mut receipt = None;
    unsafe { material.unwrap().begin_return(&mut receipt) }
        .ok()
        .unwrap();
    let receipt = receipt.unwrap();
    assert_eq!(receipt.finish(Fast).unwrap().allocation, next_allocation);
    receipt.acknowledge().unwrap();
    owner.nest().begin_release_span(reused).unwrap();
    owner.finish_release_span(reused).unwrap();
    assert_eq!(tree.allowance.balance(), Ok(before));
    limen_server::metal::platform::boot::treaty::write(
        "PASS nest-device-projection same-mapping=1 closed-source=1 distinct-rights=1 retained-address=1 revoked=1 last-refund=1\n",
    );
    limen_server::metal::platform::boot::treaty::write(
        "PASS nest-projected-dma cpu-va-equals-iova=1 edu-read=1 read-only-denied=1 edu-write=1 revoke-before-observe=1 drain-held=1 partial-submit=1 original-refund=1\n",
    );
}

fn arm(
    owner: &mut external::Custody,
    projection: nest::ProjectionId,
    grant: pend::HoldingAccess<nest::ContextPermit>,
    source: &'static external::RequesterSlot,
) -> external::RequesterAssociation {
    let binding = owner
        .bind_projected_requester(projection, grant, source, 3, Fast)
        .unwrap();
    installed(owner, binding, source)
}

fn installed(
    owner: &mut external::Custody,
    binding: external::RequesterAssociation,
    source: &'static external::RequesterSlot,
) -> external::RequesterAssociation {
    for _ in 0..100_000 {
        if owner.advance_requester(binding, source, Fast).unwrap()
            == external::RequesterProgress::Installed
        {
            return binding;
        }
    }
    panic!("projected binding did not install")
}

fn returned(
    owner: &mut external::Custody,
    binding: external::RequesterAssociation,
    source: &'static external::RequesterSlot,
) {
    assert!(matches!(source.detach_command(), Err(nest::Error::Busy)));
    super::smp::await_condition(
        || match owner.advance_requester(binding, source, Fast).unwrap() {
            external::RequesterProgress::Pending => false,
            external::RequesterProgress::Installed => panic!("accepted request reopened"),
            external::RequesterProgress::Returned => true,
        },
        "original job did not drain",
    );
    assert_eq!(source.association(), Ok(None));
}
