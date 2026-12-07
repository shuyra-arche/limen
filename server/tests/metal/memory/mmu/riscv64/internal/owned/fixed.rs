//! Original fixed RAM relation, retained until the Bare Unit really leaves.
#[path = "../../../../../../basis/nest/retirement_owner.rs"]
mod retirement_owner;
use super::*;
use guest::execution::Resident;
use limen_server::basis::cage::{CageStorage, ObjectProgress, ObjectSlot, Published};
use limen_server::basis::nest::ProjectionStorage;
use limen_server::basis::nest::{ContextClose, ContextPublication};
use limen_server::cross::admission;
use limen_server::cross::continuation::Current;
use limen_server::cross::continuation::ending;
use limen_server::cross::occupancy::Error as OccupancyError;
use limen_server::cross::occupancy::entry as occupancy_entry;
use limen_server::cross::occupancy::leave as occupancy_leave;
use limen_server::{
    basis::{
        cell::{
            self, AccessId, AccessPreparation, AccessRequest, AccessStorage, CellObject,
            CellPermit, CellReturn, Rights,
            direct::{ByteRequest, ControlOwner, Operation, Outcome, Permit, PublishedControl},
        },
        unit::End,
    },
    cross::mapping::{fixed as fixed_path, internal::Source},
    metal::{platform::description::treaty::devicetree::DeviceTree, processor::treaty::RiscvCpus},
};
use limen_treaty::model::ByteOffset;

#[path = "../../../../../../basis/ordinary_ram/allocation.rs"]
mod allocation;

const END: u64 = BASE + PAGES as u64 * PAGE;
const START: u64 = END - PAGE;
const BYTE: u64 = START + 11;
const NEIGHBOR: u64 = BYTE - 1;
static CELL_HOME: CageStorage = CageStorage::new();
static CELL_OBJECT: ObjectSlot<CellObject> = ObjectSlot::new();
static CELL_RETURN: CellReturn = CellReturn::new();
static PHYSICAL: HoldingSlot<CellPermit> = HoldingSlot::new();
static DIRECT_PHYSICAL: HoldingSlot<CellPermit> = HoldingSlot::new();
static NEIGHBOR_PHYSICAL: HoldingSlot<CellPermit> = HoldingSlot::new();
static INPUT: AccessPreparation = AccessPreparation::new();
static DIRECT: ByteRequest = ByteRequest::new();
static DIRECT_CONTROL: ObjectSlot<ControlOwner> = ObjectSlot::new();
static BYTE_INPUT: AccessPreparation = AccessPreparation::new();
type BytePermit = pend::HoldingAccess<Permit>;
static QUALIFICATION: nest::Qualification = nest::Qualification::new();
static PROCESSOR_SOURCE: Source = Source::new(&QUALIFICATION);

pub(super) struct Input {
    nest: &'static Nest,
    object: Published<CellObject>,
    supply: &'static PendPool<CellPermit>,
    management_supply: &'static PendPool<nest::NestManagement>,
    context_supply: &'static PendPool<nest::ContextPermit>,
    controls: &'static PendPool<Permit>,
    control: PublishedControl,
    firmware: core::ops::Range<usize>,
}

fn use_byte(current: &mut Current) -> u64 {
    assert_eq!(Context::current(), Some(Context::BARE));
    assert_eq!(current.processor(), smp::peer());
    assert_eq!(unsafe { (BYTE as *const u8).read_volatile() }, 0x16);
    unsafe { (BYTE as *mut u8).write_volatile(0x4a) };
    current.yield_now().unwrap();
    panic!("closed Fixed Unit resumed")
}

fn retain_byte(current: &mut Current) -> u64 {
    assert_eq!(Context::current(), Some(Context::BARE));
    assert_eq!(current.processor(), smp::peer());
    assert_eq!(unsafe { (BYTE as *const u8).read_volatile() }, 0x4a);
    current.yield_now().unwrap();
    panic!("Unit with a closed Fixed qualification resumed")
}

static HOME: CageStorage = CageStorage::new();
static CLOSE: nest::NestClose = nest::NestClose::new();
static MANAGE: HoldingSlot<nest::NestManagement> = HoldingSlot::new();
static PROJECT: HoldingSlot<nest::ContextPermit> = HoldingSlot::new();
static GRANT: HoldingSlot<nest::ContextPermit> = HoldingSlot::new();
static RETIRE: nest::MappingRetirement = nest::MappingRetirement::new();
static WITHDRAW: nest::ProjectionRetirement = nest::ProjectionRetirement::new();
struct Fixed<'control, 'scope> {
    object: limen_server::basis::cage::Published<nest::NestOwner>,
    custody: fixed_path::Custody<'control, 'scope>,
    nest: &'static Nest,
    owner: nest::NestId,
    management: pend::HoldingAccess<nest::NestManagement>,
    management_supply: &'static PendPool<nest::NestManagement>,
    context_supply: &'static PendPool<nest::ContextPermit>,
    context: nest::ContextId,
    permit: pend::HoldingAccess<nest::ContextPermit>,
}
#[inline(never)]
fn open<'control, 'scope>(
    input: &Input,
    control: &'control limen_server::metal::memory::mmu::treaty::LocalContext<'scope>,
) -> Fixed<'control, 'scope> {
    let nest = input.nest;
    let context_supply = input.context_supply;
    let window = InternalAddress::new(START)
        .range(ByteLength::new(PAGE))
        .unwrap();
    let home = HOME.create().unwrap();
    let nest::NestPublication {
        id: owner,
        management,
        object,
        ..
    } = nest
        .publish_empty(
            home.directory(),
            window.into(),
            RootSupply::new(input.management_supply, &MANAGE),
            &CLOSE,
            Fast,
        )
        .unwrap();
    let (custody, permit, _) = unsafe {
        fixed_path::attach(
            nest,
            management,
            {
                static CLOSE: ContextClose = ContextClose::new();
                ContextPublication::new(RootSupply::new(context_supply, &GRANT), &CLOSE)
            },
            control,
            &PROCESSOR_SOURCE,
            Fast,
        )
    }
    .unwrap();
    assert!(
        nest.inspect_context(permit, Fast)
            .unwrap()
            .custody
            .is_some()
    );
    let context = custody.context();
    assert_eq!(custody.observe_context(context).unwrap().root, None);
    Fixed {
        object,
        custody,
        nest,
        owner,
        management,
        management_supply: input.management_supply,
        context_supply,
        context,
        permit,
    }
}
fn prepare_byte(physical: pend::HoldingAccess<CellPermit>, rights: Rights) -> AccessId {
    let region = ByteOffset::new(BYTE - START)
        .range(ByteLength::new(1))
        .unwrap();
    BYTE_INPUT
        .prepare(
            physical,
            region,
            AccessRequest::for_direct_bytes(&DIRECT, rights),
            Fast,
        )
        .unwrap()
}

#[inline(never)]
fn seed_byte(
    fixed: &Fixed<'_, '_>,
    direct: pend::HoldingAccess<CellPermit>,
    physical: pend::HoldingAccess<CellPermit>,
    control: &PublishedControl,
    controls: &'static PendPool<Permit>,
) -> BytePermit {
    static CONTROL: HoldingSlot<Permit> = HoldingSlot::new();
    let (permit, _) = control
        .issue(RootSupply::new(controls, &CONTROL), Fast)
        .unwrap();
    let write = prepare_byte(direct, Rights::READ_WRITE);
    DIRECT
        .submit_prepared(&BYTE_INPUT, write, permit, Operation::Write(0x16), Fast)
        .unwrap();
    let region = ByteOffset::new(BYTE - START)
        .range(ByteLength::new(1))
        .unwrap();
    assert_eq!(
        INPUT.prepare(
            physical,
            region,
            AccessRequest::for_admitted(fixed.context, QUALIFICATION.id(), Rights::READ_WRITE),
            Fast
        ),
        Err(cell::Error::Occupied)
    );
    assert_eq!(INPUT.observe(), Ok(None));
    assert_eq!(DIRECT.advance(write, Fast), Ok(Outcome::Written));
    DIRECT.forget(write).unwrap();
    permit
}

#[inline(never)]
fn map(
    fixed: &Fixed<'_, '_>,
    physical: pend::HoldingAccess<CellPermit>,
) -> (
    nest::ProjectionId,
    limen_server::basis::cell::AccessId,
    pend::BranchRevoker,
) {
    let Fixed {
        nest,
        context,
        permit,
        ..
    } = *fixed;
    let (project, revoke) = nest
        .derive_context(
            fixed.owner,
            permit,
            fixed.context_supply,
            &PROJECT,
            nest::ContextRights::only(nest::ContextOperation::Project),
            Fast,
        )
        .unwrap();
    let region = ByteOffset::new(11).range(ByteLength::new(1)).unwrap();
    let access = INPUT
        .prepare(
            physical,
            region,
            AccessRequest::for_admitted(context, QUALIFICATION.id(), Rights::READ_WRITE),
            Fast,
        )
        .unwrap();
    assert_eq!(
        unsafe {
            fixed.custody.map(
                fixed.management,
                context,
                project,
                InternalAddress::new(BYTE + 1),
                &INPUT,
                access,
                Fast,
            )
        },
        Err(nest::Error::Scope)
    );
    let mapping = unsafe {
        fixed.custody.map(
            fixed.management,
            context,
            project,
            InternalAddress::new(BYTE),
            &INPUT,
            access,
            Fast,
        )
    }
    .unwrap();
    let view = mapping;
    assert_eq!(
        fixed.custody.advance_projection(view, Fast),
        Ok(nest::ProjectionProgress::Active)
    );
    assert_eq!(
        fixed.custody.protect(view, 1, Rights::READ, permit, Fast),
        Err(nest::Error::Scope)
    );
    assert_eq!(
        fixed
            .custody
            .protect(view, 1, Rights::READ_WRITE, permit, Fast),
        Ok(())
    );
    project.release().unwrap();
    (mapping, access, revoke)
}
#[inline(never)]
fn run(fixed: &Fixed<'_, '_>, execution: &'static Resident) -> limen_server::basis::unit::UnitId {
    let permit = fixed.permit;
    let bind = || unsafe {
        limen_server::cross::founding::create_with_context_permit(
            &execution.units,
            use_byte,
            fixed.custody.execution_binding()?,
            permit,
            None,
        )
    };
    let unit = bind().unwrap();
    admission::submit(&execution.units, &execution.room, unit).unwrap();
    let enter = || {
        occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
        )
    };
    let occupied = enter().unwrap().unwrap();
    assert_eq!(occupied.unit(), unit);
    // Even a yielded Unit retains the original Room occupancy up to Vacate.
    assert!(
        unsafe {
            ending::stop_ready_fixed(&execution.units, &execution.room, &fixed.custody, unit)
        }
        .is_err()
    );
    occupancy_leave::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        occupied,
    )
    .unwrap();
    admission::withdraw_ready(
        &execution.units,
        &execution.room,
        unit,
        occupied.admission(),
    )
    .unwrap();
    assert_eq!(execution.units.context(unit), Ok(Some(fixed.context)));
    // The new admission must still honor this projection's subsequent revocation.
    let readmitted = admission::submit(&execution.units, &execution.room, unit).unwrap();
    assert_ne!(readmitted, occupied.admission());
    assert_eq!(unsafe { (BYTE as *const u8).read_volatile() }, 0x4a);
    unit
}
#[inline(never)]
fn withdraw(
    revoke: pend::BranchRevoker,
    physical: pend::BranchRevoker,
    fixed: &Fixed<'_, '_>,
    execution: &'static Resident,
    mapping: nest::ProjectionId,
    unit: limen_server::basis::unit::UnitId,
    (read, byte_permit): (AccessId, BytePermit),
) -> nest::Exclusion {
    let Fixed { nest, permit, .. } = *fixed;
    let view = mapping;
    let bind = || unsafe {
        limen_server::cross::founding::create_with_context_permit(
            &execution.units,
            use_byte,
            fixed.custody.execution_binding()?,
            permit,
            None,
        )
    };
    let enter = || {
        occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
        )
    };
    let exclusion = fixed.custody.prepay_exclusion(view, permit, Fast).unwrap();
    assert_eq!(exclusion.source.qualification(), QUALIFICATION.id());
    assert_eq!(nest.exclusion_at(fixed.owner, 0), Ok(Some(exclusion)));
    assert_eq!(
        fixed.custody.prepay_exclusion(view, permit, Fast),
        Err(nest::Error::Capacity)
    );
    assert_eq!(
        fixed.custody.settle_exclusion(exclusion),
        Err(nest::Error::Busy)
    );
    let physical_sweep = physical.revoke().unwrap();
    assert!(matches!(
        enter(),
        Err(OccupancyError::Nest(nest::Error::Shut))
    ));
    assert_ne!(
        nest.advance_revoke(fixed.owner, &physical_sweep, Fast),
        Ok(nest::RevocationProgress::Settled)
    );
    // The independent Context branch still owns its original registration.
    let sweep = revoke.revoke().unwrap();
    assert_eq!(
        nest.unproject_observed(view, 2, permit, &WITHDRAW, Fast),
        Err(nest::Error::State)
    );
    nest.unproject_observed(view, 1, permit, &WITHDRAW, Fast)
        .unwrap();
    nest.unmap_observed(fixed.management, mapping.mapping(), &RETIRE, Fast)
        .unwrap();
    assert!(bind().is_err());
    assert!(enter().is_err());
    assert_eq!(
        fixed.custody.advance_projection(view, Fast),
        Ok(nest::ProjectionProgress::Pending)
    );
    assert_eq!(RETIRE.observe(mapping.mapping()), Ok(None));
    assert_eq!(
        DIRECT.submit_prepared(&BYTE_INPUT, read, byte_permit, Operation::Read, Fast),
        Err(cell::Error::Occupied)
    );
    assert_eq!(BYTE_INPUT.observe(), Ok(Some(read)));
    unsafe { ending::stop_ready_fixed(&execution.units, &execution.room, &fixed.custody, unit) }
        .unwrap();
    assert_eq!(RETIRE.observe(mapping.mapping()), Ok(None));
    ending::finish_end(&execution.units, &execution.room, unit).unwrap();
    assert_eq!(execution.units.reap(unit), Ok(End::Cancelled));
    assert_eq!(
        fixed.custody.advance_projection(view, Fast),
        Ok(nest::ProjectionProgress::Removed)
    );
    assert!(
        (0..32).any(|_| nest.advance_revoke(fixed.owner, &sweep, Fast).unwrap()
            == nest::RevocationProgress::Settled)
    );
    assert!((0..32).any(|_| {
        nest.advance_revoke(fixed.owner, &physical_sweep, Fast)
            .unwrap()
            == nest::RevocationProgress::Settled
    }));
    exclusion
}
#[inline(never)]
fn retire(
    fixed: &mut Fixed<'_, '_>,
    execution: &'static Resident,
    physical: pend::HoldingAccess<CellPermit>,
    mapping: nest::ProjectionId,
    access: limen_server::basis::cell::AccessId,
    exclusion: nest::Exclusion,
) {
    let Fixed {
        nest,
        context,
        permit,
        owner,
        management,
        ..
    } = *fixed;
    let view = mapping;
    let region = ByteOffset::new(11).range(ByteLength::new(1)).unwrap();
    assert_eq!(nest.exclusion_at(owner, 0), Ok(Some(exclusion)));
    let retry = INPUT
        .prepare(
            physical,
            region,
            AccessRequest::for_admitted(context, QUALIFICATION.id(), Rights::READ_WRITE),
            Fast,
        )
        .unwrap();
    assert_eq!(
        unsafe {
            fixed.custody.map(
                fixed.management,
                context,
                permit,
                InternalAddress::new(BYTE),
                &INPUT,
                retry,
                Fast,
            )
        },
        Err(nest::Error::Conflict)
    );
    fixed.custody.settle_exclusion(exclusion).unwrap();
    assert_eq!(nest.exclusion_at(owner, 0), Ok(None));
    assert_eq!(
        fixed.custody.settle_exclusion(exclusion),
        Err(nest::Error::Gone)
    );
    let next = unsafe {
        fixed.custody.map(
            fixed.management,
            context,
            permit,
            InternalAddress::new(BYTE),
            &INPUT,
            retry,
            Fast,
        )
    }
    .unwrap();
    assert_ne!(mapping, next);
    assert_eq!(
        fixed.custody.advance_projection(next, Fast),
        Ok(nest::ProjectionProgress::Active)
    );
    let retained = fixed.custody.prepay_exclusion(next, permit, Fast).unwrap();
    let unit = unsafe {
        limen_server::cross::founding::create_with_context_permit(
            &execution.units,
            retain_byte,
            fixed.custody.execution_binding().unwrap(),
            permit,
            None,
        )
    }
    .unwrap();
    admission::submit(&execution.units, &execution.room, unit).unwrap();
    let occupied = occupancy_entry::enter(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
    )
    .unwrap()
    .unwrap();
    assert_eq!(occupied.unit(), unit);
    occupancy_leave::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        occupied,
    )
    .unwrap();
    QUALIFICATION.close().unwrap();
    assert_eq!(
        nest.observe_context(context).unwrap().phase,
        nest::Phase::Open
    );
    assert_eq!(
        fixed
            .custody
            .protect(next, 1, Rights::READ_WRITE, permit, Fast),
        Err(nest::Error::Shut)
    );
    nest.unproject(next, 1).unwrap();
    assert_eq!(
        fixed.custody.advance_projection(next, Fast),
        Ok(nest::ProjectionProgress::Pending)
    );
    nest.shut_context_authorized(permit, Fast).unwrap();
    assert_eq!(
        fixed.custody.advance_context_retirement(Fast),
        Ok(nest::Progress::Pending)
    );
    assert_eq!(
        nest.observe_context(context).unwrap().phase,
        nest::Phase::Shutting
    );
    unsafe { ending::stop_ready_fixed(&execution.units, &execution.room, &fixed.custody, unit) }
        .unwrap();
    // Room is no longer running this Unit, but Ended must consume the Seat.
    assert_eq!(
        fixed.custody.advance_context_retirement(Fast),
        Ok(nest::Progress::Pending)
    );
    assert_eq!(
        nest.observe_context(context).unwrap().phase,
        nest::Phase::Shutting
    );
    ending::finish_end(&execution.units, &execution.room, unit).unwrap();
    assert_eq!(execution.units.reap(unit), Ok(End::Cancelled));
    assert_eq!(
        fixed.custody.advance_projection(next, Fast),
        Ok(nest::ProjectionProgress::Removed)
    );
    fixed.custody.settle_exclusion(retained).unwrap();
    assert_eq!(nest.retire_empty_context(context), Err(nest::Error::Busy));
    management.release().unwrap();
    let (close_owner, metadata) = retirement_owner::detach(&fixed.object, &CLOSE);
    close_owner.shut(Fast).unwrap();
    let mut returned = false;
    for _ in 0..8 {
        if !returned {
            returned =
                fixed.custody.advance_context_retirement(Fast).unwrap() == nest::Progress::Retired;
        }
        if nest.advance_retirement(owner).unwrap() == nest::Progress::Retired {
            break;
        }
    }
    assert!(returned);
    let receipt = RETIRE.observe(mapping.mapping()).unwrap().unwrap();
    assert_eq!(receipt.mapping, mapping.mapping());
    assert_eq!(
        receipt.range,
        InternalAddress::new(BYTE)
            .range(ByteLength::new(1))
            .unwrap()
            .into()
    );
    RETIRE.acknowledge(receipt).unwrap();
    let withdrawn = WITHDRAW.observe(view).unwrap().unwrap();
    assert_eq!((withdrawn.access, withdrawn.revision), (access, 1));
    WITHDRAW.acknowledge(withdrawn).unwrap();
    close_owner.acknowledge(Fast).unwrap();
    retirement_owner::root(management.pend_id(), |cursor| {
        metadata.discover_root(fixed.management_supply, cursor, 64)
    })
    .reclaim(Fast)
    .unwrap();
    assert!(matches!(
        metadata.retire(Fast),
        Err(limen_server::basis::cage::Error::Pend(
            pend::Error::References
        ))
    ));
    assert!(matches!(
        fixed
            .context_supply
            .advance_child_reclamation(&mut RecordCursor::default(), 64, Fast),
        Ok(RetirementProgress::Reclaimed(_))
    ));
    permit.release().unwrap();
    retirement_owner::root(permit.pend_id(), |cursor| {
        metadata.discover_root(fixed.context_supply, cursor, 64)
    })
    .reclaim(Fast)
    .unwrap();
    metadata.retire(Fast).unwrap();
    assert_eq!(Context::current(), Some(Context::BARE));
}

// Both bytes lie in one aligned four-byte PMP granule on QEMU virt.
// The lower byte carries its own read-only Cell grant and mapping identity.
#[inline(never)]
fn map_neighbor(
    fixed: &Fixed<'_, '_>,
    physical: pend::HoldingAccess<CellPermit>,
) -> (nest::ProjectionId, limen_server::basis::cell::AccessId) {
    static ADMIT: AccessPreparation = AccessPreparation::new();
    let bytes = ByteOffset::new(NEIGHBOR - START)
        .range(ByteLength::new(1))
        .unwrap();
    let access = ADMIT
        .prepare(
            physical,
            bytes,
            AccessRequest::for_admitted(fixed.context, QUALIFICATION.id(), Rights::READ),
            Fast,
        )
        .unwrap();
    let mapping = unsafe {
        fixed.custody.map(
            fixed.management,
            fixed.context,
            fixed.permit,
            InternalAddress::new(NEIGHBOR),
            &ADMIT,
            access,
            Fast,
        )
    }
    .unwrap();
    assert_eq!(
        fixed
            .custody
            .protect(mapping, 1, Rights::READ_WRITE, fixed.permit, Fast),
        Err(nest::Error::Scope)
    );
    assert_eq!(
        fixed
            .custody
            .protect(mapping, 1, Rights::READ, fixed.permit, Fast),
        Ok(())
    );
    (mapping, access)
}

fn read_neighbor(current: &mut Current) -> u64 {
    assert_eq!(current.processor(), smp::peer());
    assert_eq!(Context::current(), Some(Context::BARE));
    u64::from(unsafe { (NEIGHBOR as *const u8).read_volatile() })
}

// The old Unit's actual departure allowed its withdrawn view to retire.
// The distinct original grant still authorizes its byte for a new Unit.
#[inline(never)]
fn settle_neighbor(
    fixed: &Fixed<'_, '_>,
    execution: &'static Resident,
    mapping: nest::ProjectionId,
    access: limen_server::basis::cell::AccessId,
) {
    static RECEIPT: nest::ProjectionRetirement = nest::ProjectionRetirement::new();
    let view = mapping;
    assert_eq!(fixed.nest.context_projection(fixed.context), Ok(Some(view)));
    assert_eq!(
        fixed.custody.advance_projection(view, Fast),
        Ok(nest::ProjectionProgress::Active)
    );
    let unit = unsafe {
        limen_server::cross::founding::create_with_context_permit(
            &execution.units,
            read_neighbor,
            fixed.custody.execution_binding().unwrap(),
            fixed.permit,
            None,
        )
    }
    .unwrap();
    admission::submit(&execution.units, &execution.room, unit).unwrap();
    let occupied = occupancy_entry::enter(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
    )
    .unwrap()
    .unwrap();
    assert_eq!(occupied.unit(), unit);
    occupancy_leave::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        occupied,
    )
    .unwrap();
    ending::finish_end(&execution.units, &execution.room, unit).unwrap();
    // Private Cell construction initialized the whole original Cell to zero. Only BYTE
    // was granted to the old Unit for its single volatile write.
    assert_eq!(execution.units.reap(unit), Ok(End::Returned { value: 0 }));
    fixed
        .nest
        .unproject_observed(view, 1, fixed.permit, &RECEIPT, Fast)
        .unwrap();
    assert_eq!(RECEIPT.observe(view), Ok(None));
    assert_eq!(
        fixed.custody.advance_projection(view, Fast),
        Ok(nest::ProjectionProgress::Removed)
    );
    let original = RECEIPT.observe(view).unwrap().unwrap();
    assert_eq!(original.access, access);
    RECEIPT.acknowledge(original).unwrap();
}

pub(super) fn on_peer(input: Input, execution: &'static Resident) {
    let supply = input.supply;
    let firmware = unsafe {
        core::slice::from_raw_parts(input.firmware.start as *const u8, input.firmware.len())
    };
    let dt = DeviceTree::new(firmware).unwrap();
    let cpus = RiscvCpus::read(&dt).unwrap().unwrap();
    let cpu = cpus.cpu(smp::peer() as u64).unwrap();
    let control = unsafe { admit_context(RiscvMmu::describe(&cpu).unwrap().unwrap()) }.unwrap();
    let mut fixed = open(&input, &control);
    let bytes = ByteOffset::new(BYTE - START)
        .range(ByteLength::new(1))
        .unwrap();
    let request =
        AccessRequest::for_admitted(fixed.context, QUALIFICATION.id(), Rights::READ_WRITE);
    let (physical, physical_revoke) = input
        .object
        .issue_access(RootSupply::new(supply, &PHYSICAL), bytes, request, Fast)
        .unwrap();
    let (direct, _) = input
        .object
        .issue_access(
            RootSupply::new(supply, &DIRECT_PHYSICAL),
            bytes,
            AccessRequest::for_direct_bytes(&DIRECT, Rights::READ_WRITE),
            Fast,
        )
        .unwrap();
    let neighbor_bytes = ByteOffset::new(NEIGHBOR - START)
        .range(ByteLength::new(1))
        .unwrap();
    let (neighbor_physical, _) = input
        .object
        .issue_access(
            RootSupply::new(supply, &NEIGHBOR_PHYSICAL),
            neighbor_bytes,
            AccessRequest::for_admitted(fixed.context, QUALIFICATION.id(), Rights::READ),
            Fast,
        )
        .unwrap();
    let permit = seed_byte(&fixed, direct, physical, &input.control, input.controls);
    let (mapping, access, revoke) = map(&fixed, physical);
    let (neighbor, neighbor_access) = map_neighbor(&fixed, neighbor_physical);
    let read = prepare_byte(direct, Rights::READ);
    physical.release().unwrap();
    neighbor_physical.release().unwrap();
    assert!(
        cell_access::root(supply, &input.object, physical.pend_id())
            .reclaim(Fast)
            .is_err()
    );
    assert!(
        cell_access::root(supply, &input.object, neighbor_physical.pend_id())
            .reclaim(Fast)
            .is_err()
    );
    assert_eq!(
        DIRECT.submit_prepared(&BYTE_INPUT, read, permit, Operation::Read, Fast),
        Err(cell::Error::Occupied)
    );
    let unit = run(&fixed, execution);
    let exclusion = withdraw(
        revoke,
        physical_revoke,
        &fixed,
        execution,
        mapping,
        unit,
        (read, permit),
    );
    cell_access::root(supply, &input.object, physical.pend_id())
        .reclaim(Fast)
        .unwrap();
    // Direct ownership covers the entire original Cell. Its neighbor still
    // has a retained grant after the first projection has retired.
    assert_eq!(
        DIRECT.submit_prepared(&BYTE_INPUT, read, permit, Operation::Read, Fast),
        Err(cell::Error::Occupied)
    );
    settle_neighbor(&fixed, execution, neighbor, neighbor_access);
    cell_access::root(supply, &input.object, neighbor_physical.pend_id())
        .reclaim(Fast)
        .unwrap();
    let (next, _) = input
        .object
        .issue_access(RootSupply::new(supply, &PHYSICAL), bytes, request, Fast)
        .unwrap();
    retire(&mut fixed, execution, next, mapping, access, exclusion);
    next.release().unwrap();
    cell_access::root(supply, &input.object, next.pend_id())
        .reclaim(Fast)
        .unwrap();
    DIRECT
        .submit_prepared(&BYTE_INPUT, read, permit, Operation::Read, Fast)
        .unwrap();
    assert_eq!(DIRECT.advance(read, Fast), Ok(Outcome::Read(0x4a)));
    DIRECT.forget(read).unwrap();
    permit.release().unwrap();
    DIRECT.shut().unwrap();
    direct_control::finish(
        input.control,
        &DIRECT_CONTROL,
        input.controls,
        &[permit.pend_id()],
    );
    direct.release().unwrap();
    cell_access::root(supply, &input.object, direct.pend_id())
        .reclaim(Fast)
        .unwrap();
    input.object.revoke(Fast).unwrap();
    assert!((0..32).any(|_| input.object.advance(Fast).unwrap() == ObjectProgress::Detached));
    let original = CELL_OBJECT.returned().unwrap().unwrap();
    original.take().unwrap().release(Fast).ok().unwrap();
    original.retire(Fast).unwrap();
}

#[inline(never)]
pub(super) fn check(
    tree: &Tree<'_>,
    boot: &Boot<'_>,
    supply: &'static PendPool<CellPermit>,
    management_supply: &'static PendPool<nest::NestManagement>,
    context_supply: &'static PendPool<nest::ContextPermit>,
    controls: &'static PendPool<Permit>,
) {
    static ALLOCATION: AllocationConstruction = AllocationConstruction::new();
    static SPEND: InitialSpend = InitialSpend::for_cells();
    static mut ACCESSES: AccessStorage<3> = AccessStorage::new();
    static mut SLOT: MaybeUninit<CellSlot> = MaybeUninit::uninit();
    let before = tree.allowance.balance().unwrap();
    let slot = unsafe {
        (&mut *(&raw mut SLOT)).write(CellSlot::for_ordinary(&mut *(&raw mut ACCESSES)).unwrap())
    };
    let (material, spending, closing) = unsafe {
        allocation::allocate(
            tree.allowance,
            extent(START, END),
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
    let home = CELL_HOME.create().unwrap();
    let object = private
        .publish_in(home.directory(), &CELL_OBJECT, &CELL_RETURN, Fast)
        .ok()
        .unwrap();
    static mut SPANS: SpanStorage<1> = SpanStorage::new();
    static mut MAPPINGS: MappingStorage<2> = MappingStorage::new();
    static mut PROJECTIONS: ProjectionStorage<2> = ProjectionStorage::new();
    static mut CONTEXTS: ContextStorage<2> = ContextStorage::new();
    static mut NEST: MaybeUninit<Nest> = MaybeUninit::uninit();
    static mut EXCLUSIONS: nest::ExclusionStorage<1> = nest::ExclusionStorage::new();
    static mut ASSOCIATIONS: limen_server::basis::nest::AssociationStorage<1> =
        limen_server::basis::nest::AssociationStorage::new();
    let nest = unsafe {
        (&mut *(&raw mut NEST)).write(
            Nest::new(
                &mut *(&raw mut SPANS),
                &mut *(&raw mut MAPPINGS),
                &mut *(&raw mut PROJECTIONS),
                &mut *(&raw mut CONTEXTS),
                &mut *(&raw mut ASSOCIATIONS),
            )
            .unwrap(),
        )
    };
    nest.track_exclusions(unsafe { &mut *(&raw mut EXCLUSIONS) })
        .unwrap();
    let control = unsafe { DIRECT.publish_in(home.directory(), &DIRECT_CONTROL, Fast) }.unwrap();
    smp::run_fixed(Input {
        nest,
        object,
        supply,
        management_supply,
        context_supply,
        controls,
        control,
        firmware: boot.device_tree().unwrap(),
    });
    home.begin_close().unwrap();
    assert!((0..16).any(|_| home.advance_close(Fast).unwrap() == CloseProgress::Retired));
    let mut material = None;
    unsafe { CELL_RETURN.retire(cell, &mut material, Fast) }.unwrap();
    let mut receipt = None;
    unsafe { material.unwrap().begin_return(&mut receipt) }
        .ok()
        .unwrap();
    let receipt = receipt.unwrap();
    assert_eq!(receipt.finish(Fast).unwrap().allocation, allocation);
    receipt.acknowledge().unwrap();
    assert_eq!(tree.allowance.balance(), Ok(before));
    limen_server::metal::platform::boot::treaty::write(
        "PASS fixed-neighbor rw-narrowing-refused=1 read-expansion-refused=1 unit-stopped=1 original-read=1 exact-receipt=1\n",
    );
    limen_server::metal::platform::boot::treaty::write(
        "PASS fixed-context bare=1 byte=1 unit=1 unmap=1 qualification-close=1 retained-stop=1 retained-exclusion=1 parent-close=1 direct-handoff=1 original-refund=1 seat-until-ended=1\n",
    );
}
