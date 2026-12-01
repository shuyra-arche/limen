//! Original fixed RAM relation, retained until the Bare Unit really leaves.
use super::*;
use guest::execution::Resident;
use limen_server::{
    basis::{
        cell::{
            self, AccessId, AccessPreparation, AccessRequest, AccessStorage, CellConstruction,
            CellId, Rights,
            direct::{ByteRequest, Operation, Outcome, Permit},
        },
        unit::End,
    },
    cross::execution::{self as handoff, Current},
    metal::{platform::description::treaty::devicetree::DeviceTree, processor::treaty::RiscvCpus},
};
use limen_treaty::model::ByteOffset;

const END: u64 = BASE + PAGES as u64 * PAGE;
const START: u64 = END - PAGE;
const BYTE: u64 = START + 11;
static DATA: CellConstruction = CellConstruction::new();
static INPUT: AccessPreparation = AccessPreparation::new();
static DIRECT: ByteRequest = ByteRequest::new();
static BYTE_INPUT: AccessPreparation = AccessPreparation::new();
type BytePermit = pend::HoldingAccess<Permit>;
pub(super) struct Input {
    nest: &'static Nest,
    cell: CellId,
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

static CLOSE: nest::NestClose = nest::NestClose::new();
static MANAGE: DirectSlot<nest::NestManagement> = DirectSlot::new();
static GRANT: DirectSlot<nest::ContextPermit> = DirectSlot::new();
static RETIRE: nest::MappingRetirement = nest::MappingRetirement::new();
static WITHDRAW: nest::ProjectionRetirement = nest::ProjectionRetirement::new();
#[derive(Clone, Copy)]
struct Fixed {
    nest: &'static Nest,
    owner: nest::NestId,
    management: pend::HoldingAccess<nest::NestManagement>,
    context: nest::ContextId,
    permit: pend::HoldingAccess<nest::ContextPermit>,
}
#[inline(never)]
fn open(input: &Input) -> Fixed {
    let firmware = unsafe {
        core::slice::from_raw_parts(input.firmware.start as *const u8, input.firmware.len())
    };
    let dt = DeviceTree::new(firmware).unwrap();
    let cpus = RiscvCpus::read(&dt).unwrap().unwrap();
    let cpu = cpus.cpu(smp::peer() as u64).unwrap();
    let control = unsafe { admit_context(RiscvMmu::describe(&cpu).unwrap().unwrap()) }.unwrap();
    let nest = input.nest;
    let window = InternalAddress::new(START)
        .range(ByteLength::new(PAGE))
        .unwrap();
    let (owner, management, _) = nest.publish_empty(window, &MANAGE, &CLOSE, Fast).unwrap();
    let (context, permit, _) =
        unsafe { nest.create_fixed_context(management, &GRANT, &control, Fast) }.unwrap();
    assert_eq!(nest.inspect_context(permit, Fast).unwrap().root, None);
    Fixed {
        nest,
        owner,
        management,
        context,
        permit,
    }
}
fn prepare_byte(cell: CellId, rights: Rights) -> AccessId {
    let region = ByteOffset::new(BYTE - START)
        .range(ByteLength::new(1))
        .unwrap();
    DATA.prepare(
        cell,
        region,
        AccessRequest::for_direct_bytes(&DIRECT, rights),
        &BYTE_INPUT,
        Fast,
    )
    .unwrap()
}

#[inline(never)]
fn seed_byte(fixed: Fixed, cell: CellId) -> BytePermit {
    static CONTROL: DirectSlot<Permit> = DirectSlot::new();
    let (permit, _) = unsafe { DIRECT.issue(&CONTROL, Fast) }.unwrap();
    let write = prepare_byte(cell, Rights::READ_WRITE);
    DIRECT
        .submit(&BYTE_INPUT, write, permit, Operation::Write(0x16), Fast)
        .unwrap();
    let region = ByteOffset::new(BYTE - START)
        .range(ByteLength::new(1))
        .unwrap();
    assert_eq!(
        DATA.prepare(
            cell,
            region,
            AccessRequest::for_context(fixed.context, Rights::READ_WRITE),
            &INPUT,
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
    fixed: Fixed,
    cell: CellId,
) -> (
    nest::MappingId,
    limen_server::basis::cell::AccessId,
    pend::BranchRevoker,
) {
    let Fixed {
        nest,
        context,
        permit,
        ..
    } = fixed;
    static PROJECT: DirectSlot<nest::ContextPermit> = DirectSlot::new();
    let (project, revoke) = nest
        .derive_context(
            fixed.owner,
            permit,
            &PROJECT,
            nest::ContextRights::Project,
            Fast,
        )
        .unwrap();
    let region = ByteOffset::new(11).range(ByteLength::new(1)).unwrap();
    let access = DATA
        .prepare(
            cell,
            region,
            AccessRequest::for_context(context, Rights::READ_WRITE),
            &INPUT,
            Fast,
        )
        .unwrap();
    assert_eq!(
        unsafe {
            nest.map_fixed(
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
        nest.map_fixed(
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
    let view = mapping.projection();
    assert_eq!(
        nest.advance_fixed(view, Fast),
        Ok(nest::ProjectionProgress::Active)
    );
    assert_eq!(
        nest.protect_fixed(view, 1, Rights::READ, permit, Fast),
        Err(nest::Error::Scope)
    );
    assert_eq!(
        nest.protect_fixed(view, 1, Rights::READ_WRITE, permit, Fast),
        Ok(())
    );
    project.release().unwrap();
    (mapping, access, revoke)
}
#[inline(never)]
fn run(fixed: Fixed, execution: &'static Resident) -> limen_server::basis::unit::UnitId {
    let Fixed {
        nest,
        context,
        permit,
        ..
    } = fixed;
    let bind = || unsafe {
        handoff::create_with_context_permit(&execution.units, use_byte, nest, context, permit, None)
    };
    let unit = bind().unwrap();
    handoff::submit(&execution.units, &execution.room, unit).unwrap();
    let enter = || {
        handoff::enter(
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
            handoff::stop_ready_fixed(&execution.units, &execution.room, nest, context, unit)
        }
        .is_err()
    );
    handoff::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        occupied,
    )
    .unwrap();
    assert_eq!(unsafe { (BYTE as *const u8).read_volatile() }, 0x4a);
    unit
}
#[inline(never)]
fn withdraw(
    revoke: pend::BranchRevoker,
    fixed: Fixed,
    execution: &'static Resident,
    mapping: nest::MappingId,
    unit: limen_server::basis::unit::UnitId,
    (read, byte_permit): (AccessId, BytePermit),
) -> nest::FixedExclusion {
    let Fixed {
        nest,
        context,
        permit,
        ..
    } = fixed;
    let view = mapping.projection();
    let bind = || unsafe {
        handoff::create_with_context_permit(&execution.units, use_byte, nest, context, permit, None)
    };
    let enter = || {
        handoff::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
        )
    };
    let exclusion = nest.prepay_fixed_exclusion(view, permit, Fast).unwrap();
    assert_eq!(
        nest.prepay_fixed_exclusion(view, permit, Fast),
        Err(nest::Error::Capacity)
    );
    assert_eq!(
        nest.settle_fixed_exclusion(exclusion),
        Err(nest::Error::Busy)
    );
    let sweep = revoke.revoke().unwrap();
    assert!(matches!(
        enter(),
        Err(handoff::Error::Nest(nest::Error::Shut))
    ));
    assert_eq!(
        nest.unproject_fixed(view, 2, permit, &WITHDRAW, Fast),
        Err(nest::Error::State)
    );
    nest.unproject_fixed(view, 1, permit, &WITHDRAW, Fast)
        .unwrap();
    nest.unmap_fixed(fixed.management, mapping, &RETIRE, Fast)
        .unwrap();
    assert!(bind().is_err());
    assert!(enter().is_err());
    assert_eq!(
        nest.advance_fixed(view, Fast),
        Ok(nest::ProjectionProgress::Pending)
    );
    assert_eq!(RETIRE.observe(mapping), Ok(None));
    assert_eq!(
        DIRECT.submit(&BYTE_INPUT, read, byte_permit, Operation::Read, Fast),
        Err(cell::Error::Occupied)
    );
    assert_eq!(BYTE_INPUT.observe(), Ok(Some(read)));
    unsafe { handoff::stop_ready_fixed(&execution.units, &execution.room, nest, context, unit) }
        .unwrap();
    assert_eq!(RETIRE.observe(mapping), Ok(None));
    handoff::finish_end(&execution.units, &execution.room, unit).unwrap();
    assert_eq!(execution.units.reap(unit), Ok(End::Cancelled));
    assert_eq!(
        nest.advance_fixed(view, Fast),
        Ok(nest::ProjectionProgress::Removed)
    );
    assert!(
        (0..32).any(|_| nest.advance_revoke(fixed.owner, &sweep, Fast).unwrap()
            == nest::RevocationProgress::Settled)
    );
    exclusion
}
#[inline(never)]
fn retire(
    fixed: Fixed,
    cell: CellId,
    mapping: nest::MappingId,
    access: limen_server::basis::cell::AccessId,
    exclusion: nest::FixedExclusion,
) {
    let Fixed {
        nest,
        context,
        permit,
        owner,
        management,
    } = fixed;
    let view = mapping.projection();
    let region = ByteOffset::new(11).range(ByteLength::new(1)).unwrap();
    assert_eq!(nest.fixed_exclusion(owner), Ok(Some(exclusion)));
    let retry = DATA
        .prepare(
            cell,
            region,
            AccessRequest::for_context(context, Rights::READ_WRITE),
            &INPUT,
            Fast,
        )
        .unwrap();
    assert_eq!(
        unsafe {
            nest.map_fixed(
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
    nest.settle_fixed_exclusion(exclusion).unwrap();
    assert_eq!(
        nest.settle_fixed_exclusion(exclusion),
        Err(nest::Error::Gone)
    );
    let next = unsafe {
        nest.map_fixed(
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
    management.release().unwrap();
    CLOSE.shut(nest, owner, Fast).unwrap();
    for _ in 0..6 {
        if nest.advance_empty_retirement(owner).unwrap() == nest::Progress::Retired {
            break;
        }
    }
    let receipt = RETIRE.observe(mapping).unwrap().unwrap();
    assert_eq!(receipt.mapping, mapping);
    assert_eq!(
        receipt.range,
        InternalAddress::new(BYTE)
            .range(ByteLength::new(1))
            .unwrap()
    );
    RETIRE.acknowledge(receipt).unwrap();
    let withdrawn = WITHDRAW.observe(view).unwrap().unwrap();
    assert_eq!((withdrawn.access, withdrawn.revision), (access, 1));
    WITHDRAW.acknowledge(withdrawn).unwrap();
    CLOSE.acknowledge(nest, owner, Fast).unwrap();
    permit.release().unwrap();
    assert_eq!(Context::current(), Some(Context::BARE));
}

pub(super) fn on_peer(input: Input, execution: &'static Resident) {
    let fixed = open(&input);
    let permit = seed_byte(fixed, input.cell);
    let (mapping, access, revoke) = map(fixed, input.cell);
    let read = prepare_byte(input.cell, Rights::READ);
    assert_eq!(
        DIRECT.submit(&BYTE_INPUT, read, permit, Operation::Read, Fast),
        Err(cell::Error::Occupied)
    );
    let unit = run(fixed, execution);
    let exclusion = withdraw(revoke, fixed, execution, mapping, unit, (read, permit));
    retire(fixed, input.cell, mapping, access, exclusion);
    DIRECT
        .submit(&BYTE_INPUT, read, permit, Operation::Read, Fast)
        .unwrap();
    assert_eq!(DIRECT.advance(read, Fast), Ok(Outcome::Read(0x4a)));
    DIRECT.forget(read).unwrap();
    permit.release().unwrap();
    DIRECT.shut().unwrap();
}

#[inline(never)]
pub(super) fn check(tree: &Tree<'_>, boot: &Boot<'_>) {
    static ALLOCATION: AllocationConstruction = AllocationConstruction::new();
    static SPEND: InitialSpend = InitialSpend::for_cells();
    static mut ACCESSES: AccessStorage<2> = AccessStorage::new();
    static mut SLOT: MaybeUninit<CellSlot> = MaybeUninit::uninit();
    let before = tree.allowance.balance().unwrap();
    let slot = unsafe {
        (&mut *(&raw mut SLOT)).write(CellSlot::for_cells(&mut *(&raw mut ACCESSES)).unwrap())
    };
    let (cell, allocation) = unsafe {
        mapping::publish_data(
            tree.allowance,
            extent(START, END),
            mapped,
            slot,
            &SPEND,
            &ALLOCATION,
            &DATA,
        )
    };
    static mut SPANS: SpanStorage<1> = SpanStorage::new();
    static mut MAPPINGS: MappingStorage<2> = MappingStorage::new();
    static mut CONTEXTS: ContextStorage<2> = ContextStorage::new();
    static mut NEST: MaybeUninit<Nest> = MaybeUninit::uninit();
    let nest = unsafe {
        (&mut *(&raw mut NEST)).write(
            Nest::new_with_contexts(
                &mut *(&raw mut SPANS),
                &mut *(&raw mut MAPPINGS),
                &mut *(&raw mut CONTEXTS),
            )
            .unwrap(),
        )
    };
    smp::run_fixed(Input {
        nest,
        cell,
        firmware: boot.device_tree().unwrap(),
    });
    DATA.shut(cell, Fast).unwrap();
    DATA.release(cell).unwrap();
    let mut material = None;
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
        "PASS fixed-context bare=1 byte=1 unit=1 unmap=1 parent-close=1 direct-handoff=1 original-refund=1\n",
    );
}
