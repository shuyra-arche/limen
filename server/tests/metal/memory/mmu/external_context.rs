//! Native UEFI device Context, with a Cell-funded table and two generations
//! of fixture-owned ordinary RAM behind the same four-byte EDU transfer.
use core::mem::MaybeUninit;
use limen_server::basis::nest::{ContextClose, ContextPublication};
use limen_server::basis::nest::{DeviceStorage, ProcessorStorage, ProjectionStorage};
use limen_server::metal::memory::access::treaty::command::Direction;
use limen_server::{
    basis::{
        cell::{AccessPreparation, AccessRequest, AccessStorage, CellOrigin, CellSlot, Rights},
        nest::{
            self, ContextPermit, ContextStorage, MappingRetirement, MappingStorage, Nest,
            NestClose, NestManagement, NestWorker, Progress, ProjectionProgress,
            ProjectionRetirement, RequesterAssociation, RequesterProgress, RequesterSlot,
            SpanStorage,
        },
        pend::{DirectSlot, HoldingAccess, initial::InitialSpend},
    },
    entry::boot::{Boot, Condition, Retirement},
    metal::{
        memory::allocator::treaty::{AllocationConstruction, Allowance, Config},
        sync::treaty::TurnMode::Fast,
    },
};
use limen_treaty::model::{
    ByteLength, ByteOffset, ExternalAddress, InternalAddress, PhysicalAddress, PhysicalRange,
};
use uefi::Status;

#[path = "external_material.rs"]
mod material;
#[path = "../../../entry/boot/material/memory.rs"]
mod memory;
#[path = "../../../basis/ordinary_ram.rs"]
mod ordinary_ram;
#[path = "../../../entry/boot/material/window.rs"]
mod window;

const PAGE: u64 = 4096;
const IOVA: u64 = 0x10_0000;
const WORD: u32 = 0x278c_d14b;

static WINDOW: window::Window<32> = window::Window::new();
static mut BUDGET: Option<Allowance> = None;
static mut STORAGE: MaybeUninit<Nest> = MaybeUninit::uninit();
static mut CONTEXTS: ContextStorage<1> = ContextStorage::new();
static mut SPANS: SpanStorage<1> = SpanStorage::new();
static mut MAPPINGS: MappingStorage<1> = MappingStorage::new();
static mut PROJECTIONS: ProjectionStorage<1> = ProjectionStorage::new();
static mut PROCESSORS: ProcessorStorage<0> = ProcessorStorage::new();
static mut TRANSFERS: nest::ProcessorTransfers<0> = nest::ProcessorTransfers::new();
static mut DEVICES: DeviceStorage<1> = DeviceStorage::new();
static CONTROL: DirectSlot<NestManagement> = DirectSlot::new();
static ADMIN: DirectSlot<ContextPermit> = DirectSlot::new();
static CLOSE: NestClose = NestClose::new();

pub(crate) fn prepare() -> Result<(), Status> {
    WINDOW.prepare()
}

fn prepare_ram(boot: &Boot<'_>) -> (&'static Allowance, u64) {
    let range = WINDOW.inspect(boot);
    // The board has already stopped all possible endpoint issuers and retained
    // its original coherent fabric. Firmware returned this range conventional.
    let mut proof = Retirement::new(range);
    unsafe {
        proof.record(Condition::NoEarlyBorrow);
        proof.record(Condition::TranslationRetired);
        proof.record(Condition::DevicesIsolated);
    }
    let mut scratch = [None; 1];
    let mut regions = boot
        .regions(ByteLength::new(PAGE), Some(&proof), &mut scratch)
        .unwrap();
    assert!(regions.entries().map(|r| r.physical).eq([range]));
    let start = range.start().get();
    let backing = memory::extent(start, start + 8 * PAGE);
    let budget = unsafe { &mut *(&raw mut BUDGET) };
    unsafe {
        regions.allocator(
            &mut Some(memory::mapped(backing)),
            Config {
                granule: ByteLength::new(PAGE),
                maximum: range.length(),
                regions: 1,
                grains: 32,
                roots: 8,
                allocations: 6,
                returns: 6,
                allowances: 1,
                edits: 128,
            },
            4 * PAGE,
            budget,
            &mut [],
        )
    }
    .unwrap()
    .unwrap();
    (budget.as_ref().unwrap(), start)
}

fn wait(
    owner: &mut NestWorker<'static, 'static, ()>,
    original: RequesterAssociation,
    source: &'static RequesterSlot,
    until: RequesterProgress,
) {
    for _ in 0..5_000_000 {
        let step = owner.advance_requester(original, source, Fast).unwrap();
        if step == until {
            return;
        }
        core::hint::spin_loop();
    }
    panic!("device association did not reach {until:?}");
}

struct Grants {
    nest: &'static Nest,
    management: HoldingAccess<NestManagement>,
    admin: HoldingAccess<ContextPermit>,
    context: nest::ContextId,
}

#[inline(never)]
fn transfer(
    owner: &mut NestWorker<'static, 'static, ()>,
    grants: &Grants,
    source: &'static RequesterSlot,
    allowance: &Allowance,
    target: PhysicalRange,
    slot: &'static CellSlot,
    direction: Direction,
) -> RequesterAssociation {
    static SOURCE: CellOrigin = CellOrigin::new();
    static ALLOCATIONS: [AllocationConstruction; 2] = [const { AllocationConstruction::new() }; 2];
    static READ: InitialSpend = InitialSpend::for_executable_cells();
    static WRITE: InitialSpend = InitialSpend::for_cells();
    static INPUT: AccessPreparation = AccessPreparation::new();
    static MAP: MappingRetirement = MappingRetirement::new();
    static VIEW: ProjectionRetirement = ProjectionRetirement::new();
    let before = allowance.balance().unwrap();
    let read = direction == Direction::ReadMemory;
    let (cell, allocation) = if read {
        unsafe {
            ordinary_ram::publish_initialized(
                allowance,
                target,
                memory::mapped,
                slot,
                &READ,
                &ALLOCATIONS[0],
                &SOURCE,
                Some(&WORD.to_le_bytes()),
            )
        }
    } else {
        unsafe {
            ordinary_ram::publish_data(
                allowance,
                target,
                memory::mapped,
                slot,
                &WRITE,
                &ALLOCATIONS[1],
                &SOURCE,
            )
        }
    };
    let context = grants.context;
    let reserve = source.reserve(context).unwrap();
    let rights = if read { Rights::READ } else { Rights::WRITE };
    let access = SOURCE
        .prepare(
            cell,
            ByteOffset::new(0).range(target.length()).unwrap(),
            AccessRequest::for_requester(context, source.id(), rights),
            &INPUT,
            Fast,
        )
        .unwrap();
    let view = owner
        .map_reserved_device(
            grants.management,
            grants.admin,
            source,
            reserve,
            ExternalAddress::new(IOVA),
            &INPUT,
            access,
            Fast,
        )
        .unwrap();
    let exclusion = owner.prepay_requester_exclusion(view, source).unwrap();
    assert_eq!(
        grants.nest.settle_requester_exclusion(exclusion, source),
        Err(nest::Error::Busy)
    );
    owner
        .observe_retirement(view.mapping(), &MAP, Fast)
        .unwrap();
    owner
        .observe_projection_retirement(view, 1, &VIEW, Fast)
        .unwrap();
    assert!(
        owner
            .bind_reserved_requester(view, grants.admin, source, reserve, u32::MAX, Fast)
            .is_err()
    );
    let original = owner
        .bind_reserved_requester(view, grants.admin, source, reserve, 1, Fast)
        .unwrap();
    wait(owner, original, source, RequesterProgress::Installed);
    {
        let denied = if read {
            Direction::WriteMemory
        } else {
            Direction::ReadMemory
        };
        assert_eq!(
            unsafe {
                owner.submit_requester_dma(original, source, ByteLength::new(4), denied, Fast)
            },
            Err(nest::Error::Scope)
        );
    }
    unsafe { owner.submit_requester_dma(original, source, ByteLength::new(4), direction, Fast) }
        .unwrap();
    owner.begin_unmap(view.mapping()).unwrap();
    assert_eq!(MAP.observe(view.mapping()), Ok(None));
    assert_eq!(VIEW.observe(view), Ok(None));
    wait(owner, original, source, RequesterProgress::Returned);
    assert_eq!(
        owner.advance_requester(original, source, Fast),
        Err(nest::Error::Gone)
    );
    assert_eq!(
        owner.advance_device_projection(view, Fast),
        Ok(ProjectionProgress::Removed)
    );
    VIEW.acknowledge(VIEW.observe(view).unwrap().unwrap())
        .unwrap();
    MAP.acknowledge(MAP.observe(view.mapping()).unwrap().unwrap())
        .unwrap();
    grants
        .nest
        .settle_requester_exclusion(exclusion, source)
        .unwrap();
    assert_eq!(
        grants.nest.settle_requester_exclusion(exclusion, source),
        Err(nest::Error::Gone)
    );
    SOURCE.shut(cell, Fast).unwrap();
    SOURCE.release_grant(cell).unwrap();
    let mut retired = None;
    unsafe { SOURCE.retire(cell, &mut retired, Fast) }.unwrap();
    let retired = retired.unwrap();
    assert_eq!(retired.physical(), target);
    // The Cell has surrendered its last mapping, the device is drained, and
    // the original allocation is still held here before its refund. Inspect
    // only this guest's privately retained, currently unborrowed RAM.
    let mut bytes = unsafe { memory::mapped(retired.physical()) };
    let actual: [u8; 4] = core::array::from_fn(|i| unsafe { bytes.bytes()[i].assume_init() });
    assert_eq!(u32::from_le_bytes(actual), WORD);
    let mut receipt = None;
    unsafe { retired.begin_return(&mut receipt) }.ok().unwrap();
    let receipt = receipt.unwrap();
    assert_eq!(receipt.finish(Fast).unwrap().allocation, allocation);
    receipt.acknowledge().unwrap();
    assert_eq!(allowance.balance(), Ok(before));
    original
}

pub(crate) fn check(
    boot: &Boot<'_>,
    source: &'static RequesterSlot,
    format: crate::ExternalFormat,
) {
    static mut DATA: MaybeUninit<CellSlot> = MaybeUninit::uninit();
    static mut ACCESSES: AccessStorage<1> = AccessStorage::new();
    let (allowance, start) = prepare_ram(boot);
    let baseline = allowance.balance().unwrap();
    let iova = ExternalAddress::new(IOVA);
    let (root, pages) = unsafe {
        material::tree(
            allowance,
            format,
            PhysicalAddress::new(start + 8 * PAGE),
            iova,
        )
    };
    let domain = InternalAddress::new(IOVA)
        .range(ByteLength::new(PAGE))
        .unwrap();
    static mut ASSOCIATIONS: limen_server::basis::nest::AssociationStorage<1> =
        limen_server::basis::nest::AssociationStorage::new();
    let nest = unsafe {
        (&mut *(&raw mut STORAGE)).write(
            Nest::new(
                &mut *(&raw mut SPANS),
                &mut *(&raw mut MAPPINGS),
                &mut *(&raw mut PROJECTIONS),
                &mut *(&raw mut CONTEXTS),
                &mut *(&raw mut TRANSFERS),
                &mut *(&raw mut ASSOCIATIONS),
            )
            .unwrap(),
        )
    };
    static mut EXCLUSIONS: nest::ExclusionStorage<1> = nest::ExclusionStorage::new();
    nest.track_exclusions(unsafe { &mut *(&raw mut EXCLUSIONS) })
        .unwrap();
    let (id, management, _) = nest
        .publish_empty(domain.into(), &CONTROL, &CLOSE, Fast)
        .unwrap();
    let materials = unsafe {
        nest::Materials::new(&mut *(&raw mut PROCESSORS), &mut *(&raw mut DEVICES))
    };
    let (mut owner, context, admin, _) = unsafe {
        nest.attach_device_context(
            management,
            root,
            materials,
            {
                static CLOSE: ContextClose = ContextClose::new();
                ContextPublication::new(&ADMIN, &CLOSE)
            },
            Fast,
        )
    }
    .ok()
    .unwrap();
    let grants = Grants {
        nest,
        management,
        admin,
        context,
    };
    let slot = unsafe {
        (&mut *(&raw mut DATA)).write(CellSlot::for_ordinary(&mut *(&raw mut ACCESSES)).unwrap())
    };
    let target = memory::extent(start + 12 * PAGE, start + 13 * PAGE);
    let first = transfer(
        &mut owner,
        &grants,
        source,
        allowance,
        target,
        slot,
        Direction::ReadMemory,
    );
    let second = transfer(
        &mut owner,
        &grants,
        source,
        allowance,
        target,
        slot,
        Direction::WriteMemory,
    );
    assert_ne!(first, second);
    assert_eq!(
        owner.advance_requester(first, source, Fast),
        Err(nest::Error::Gone)
    );
    nest.shut_context_authorized(admin, Fast).unwrap();
    admin.release().unwrap();
    for _ in 0..128 {
        if owner.advance_context_retirement(context, Fast).unwrap() == Progress::Retired {
            break;
        }
    }
    assert_eq!(nest.observe_context(context), Err(nest::Error::Gone));
    let _materials = owner.detach_external().ok().unwrap();
    CLOSE.shut(nest, id, Fast).unwrap();
    management.release().unwrap();
    assert!((0..16).any(|_| nest.advance_empty_retirement(id).unwrap() == Progress::Retired));
    CLOSE.acknowledge(nest, id, Fast).unwrap();
    pages.settle();
    assert_eq!(allowance.balance(), Ok(baseline));
    limen_server::metal::platform::boot::treaty::write(
        "PASS external-nest native=1 directions=2 denied-write=1 tag-reuse=1 original-receipts=4 exact-refunds=2\n",
    );
}
