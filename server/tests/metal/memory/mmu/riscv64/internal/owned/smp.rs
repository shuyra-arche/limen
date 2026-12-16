//! Two RV64 harts exercise the actual Unit, Cage and typed Pool owners.

use core::{
    arch::asm,
    hint::spin_loop,
    mem::MaybeUninit,
    sync::atomic::{
        AtomicBool, AtomicU64, AtomicUsize,
        Ordering::{Acquire, Relaxed, Release},
    },
};
use guest::LocalStorage;
use guest::execution::Resident;
use limen_server::basis::unit::KernelProfile;
use limen_server::cross::admission;
use limen_server::cross::continuation::ending;
use limen_server::cross::continuation::{Current, KernelBinding};
use limen_server::cross::custody::internal::{Binding, DeckSlot, Progress as CpuProgress};
use limen_server::cross::founding::Error as FoundingError;
use limen_server::cross::holding::{CageSource, SourceError};
use limen_server::cross::occupancy::entry as occupancy_entry;
use limen_server::cross::occupancy::leave as occupancy_leave;
use limen_server::cross::participation;
use metal::processor::treaty::RuntimeEntry;

use metal::model::InternalRange;
use {
    limen_server::{
        basis::{
            cage::{
                self, CageLocator, CageOwner, CageStorage, CloseProgress, LocalHandle,
                LocalReceive, Segment,
            },
            nest::{NestReserve, ViewId, ViewRetirement},
            pend::{HoldingSlot, PendPool, RootSupply},
            room::{Admissions, Occupancy, Participants},
            unit::{End, Lifecycle, Stacks, UnitRecord},
        },
        cross::span::{Error as DeliveryError, ReserveDelivery, share_reserve_to_cage},
        entry::boot::Boot,
        utils::{
            allocator::treaty::pool::{self, GroupSlot, Pool, Retirement},
            sync::treaty::{
                Supply, TurnAcquireError, TurnLock,
                TurnMode::{Fast, Slow},
                TurnWorkspace,
            },
        },
    },
    metal::{
        boot::treaty::write,
        processor::treaty::{Dispatchers, LaunchRecord, Stack, Startup, stack},
    },
    metal_riscv64::chrono::description::RiscvTimebase,
};

use super::mapping::flat_recoverable::ram_pager::waits;
use super::{
    Custody, RecordPool,
    mapping::reserve_authority,
    pool_material::{PAGE, group_extent_at, install_at},
};

type CagePool = Pool<'static, Segment>;

// Shared fault Wake/Resume previously funded 17 original participants
// and two physical grant locks. The original Recovery source now joins
// two independent pooled Nodes and their common Edge Pool, in addition
// to the original receiver and Origin locks.
static MINOR_LOCAL: LocalStorage<{ 17 + 2 + 3 }> = LocalStorage::with_idle(Supply::new());
// Only one launch record per image uses this local supply.
static MINOR_STACK: Stack<{ 32 * 1024 }> = Stack::new();
static MINOR: LaunchRecord = LaunchRecord::new(&MINOR_STACK, &MINOR_LOCAL);
static VIEW_STACK: Stack<{ stack::DISPATCHER }> = Stack::new();
static VIEW_LAUNCH: LaunchRecord = LaunchRecord::new(&VIEW_STACK, &MINOR_LOCAL);
static RUNTIME: RuntimeEntry<()> = RuntimeEntry::new(dispatch::<false>, ());
static VIEW_RUNTIME: RuntimeEntry<()> = RuntimeEntry::new(dispatch::<true>, ());
static PEER: AtomicUsize = AtomicUsize::new(usize::MAX);
static DEADLINE_TICKS: AtomicU64 = AtomicU64::new(0);
static mut EXECUTION: MaybeUninit<Resident> = MaybeUninit::uninit();
// The pageable Call path retains the original output across Leave and
// enters View admission on this Unit stack. Keep the certified range
// identical to its storage, including in unoptimized guest builds.
const CLIENT_BYTES: usize = 64 * 1024;
static mut CLIENT_STACK: Stack<CLIENT_BYTES> = Stack::new();
static CLIENT_STACK_BASE: AtomicUsize = AtomicUsize::new(0);
static mut PAGER_STACK: Stack<{ 64 * 1024 }> = Stack::new();
static mut STACKS: Stacks = Stacks::new();
static mut RECORDS: [UnitRecord<KernelBinding>; 2] = [const { UnitRecord::EMPTY }; 2];
static mut ADMISSIONS: Admissions<2> = Admissions::new();
static mut PARTICIPANTS: Participants<2> = Participants::new();
static mut DISPATCHERS: Dispatchers<Occupancy, 2> = Dispatchers::new();

static REQUEST: AtomicBool = AtomicBool::new(false);
static STARTED: AtomicBool = AtomicBool::new(false);
static PROCEED: AtomicBool = AtomicBool::new(false);
static ENDING: AtomicBool = AtomicBool::new(false);
static FINALIZE: AtomicBool = AtomicBool::new(false);
static DONE: AtomicBool = AtomicBool::new(false);
static WORK: TurnLock<Option<Work>> = TurnLock::new(None);
static SUPPLIED: TurnLock<Option<Result<(), cage::Error>>> = TurnLock::new(None);

static SOURCE: CageStorage = CageStorage::new();
static TARGET: CageStorage = CageStorage::new();
static mut TARGET_OWNER: MaybeUninit<CageOwner> = MaybeUninit::uninit();
static ROOT: HoldingSlot<NestReserve> = HoldingSlot::new();
static PATH: [HoldingSlot<NestReserve>; 3] = [const { HoldingSlot::new() }; 3];
static UNIT: TurnLock<Option<UnitWork>> = TurnLock::new(None);
static PREPARED: TurnLock<Option<[ReserveDelivery; 2]>> = TurnLock::new(None);

static FIRST_CAGE: CageStorage = CageStorage::new();
static SECOND_CAGE: CageStorage = CageStorage::new();
static RACING_CAGE: CageStorage = CageStorage::new();
static mut RACING_OWNER: MaybeUninit<CageOwner> = MaybeUninit::uninit();
static mut GROUPS: [GroupSlot<'static, Segment>; 1] = [const { GroupSlot::EMPTY }; 1];
static mut POOL: MaybeUninit<CagePool> = MaybeUninit::uninit();
const POOL_BASE: u64 = 0x8431_0000;

type FrozenRoot = metal::memory::mmu::internal::QualifiedRoot<super::CellPage>;
static RETURNED_ROOT: TurnLock<Option<FrozenRoot>> = TurnLock::new(None);

/// The major keeps the checked firmware bytes mapped until this handshake
/// returns. The root covers the peer's resident stack, text and data.
pub(super) fn use_retained_root(
    root: FrozenRoot,
    physical: PhysicalAddress,
    firmware: core::ops::Range<usize>,
) -> FrozenRoot {
    issue(Work::UseRoot(root, physical, firmware));
    await_flag(&DONE, "peer withdrew the original frozen tree");
    RETURNED_ROOT.acquire(|slot| slot.take().unwrap()).unwrap()
}

pub(super) fn distinct_nest(
    root: FrozenRoot,
    firmware: core::ops::Range<usize>,
    test: super::distinct::Peer,
    reserve_supply: &'static PendPool<NestReserve>,
    management_supply: &'static PendPool<super::nest::NestManagement>,
    context_supply: &'static PendPool<super::nest::DeckPermit>,
    inspect: impl FnOnce(),
) {
    // Build and exercise the logical directory on the major before handing the
    // installed profile to the peer's bounded dispatcher stack.
    let domain = super::distinct::check_empty_domain(management_supply, context_supply);
    issue(Work::DistinctStart(root, firmware, domain));
    await_flag(&DONE, "peer published its Nest");
    issue(Work::DistinctMap(test));
    await_flag(&DONE, "peer Nest owns a Mapping at the common address");
    inspect();
    issue(Work::DistinctClose(reserve_supply));
    await_flag(&DONE, "peer Nest returned its Mapping and original root");
}

pub(super) fn run_root_round_trip() {
    issue(Work::RootRoundTrip);
    await_flag(&DONE, "minor returned both exact roots");
}

pub(super) fn start_peer_unit_switch() {
    issue(Work::PeerUnitSwitch);
}

pub(super) fn wait_peer_unit_switch() {
    await_flag(
        &DONE,
        "peer ran the original Unit and returned both local duties",
    );
}

pub(super) fn client_stack() -> core::ops::Range<usize> {
    let base = CLIENT_STACK_BASE.load(Relaxed);
    base..base + CLIENT_BYTES
}

fn use_root(root: FrozenRoot, physical: PhysicalAddress, firmware: core::ops::Range<usize>) {
    use metal::{
        description::treaty::devicetree::DeviceTree,
        memory::mmu::internal::riscv64::{
            context::Context, description::RiscvMmu, installation::admit_context,
        },
        processor::treaty::RiscvCpus,
    };
    let bytes = unsafe { core::slice::from_raw_parts(firmware.start as *const u8, firmware.len()) };
    let tree = DeviceTree::new(bytes).unwrap();
    let cpus = RiscvCpus::read(&tree).unwrap().unwrap();
    let cpu = cpus.cpu(PEER.load(Relaxed) as u64).unwrap();
    let mmu = RiscvMmu::describe(&cpu).unwrap().unwrap();
    let mut control = unsafe { admit_context(mmu) }.unwrap();
    assert_eq!(Context::current(), Some(Context::BARE));
    let mut installed = unsafe { root.bind(&mut control, Fast) }.ok().unwrap();
    unsafe { installed.install() }.unwrap();
    assert_eq!(Context::current(), Context::paged(super::FORMAT, physical));
    let value: u64;
    unsafe {
        asm!("ld {}, 0({})", out(reg) value, in(reg) super::ALIAS, options(nostack, readonly))
    };
    assert_eq!(value, super::WITNESS.0[0]);
    unsafe { installed.restore() }.unwrap();
    assert_eq!(Context::current(), Some(Context::BARE));
    let root = installed.detach(Fast).ok().unwrap();
    RETURNED_ROOT
        .acquire(|slot| assert!(slot.replace(root).is_none()))
        .unwrap();
}

use limen_server::basis::nest::{DeckId, NestStorage};
use metal::memory::mmu::treaty::LocalContext;
use metal::model::PhysicalAddress;

type PeerCounter = metal_riscv64::chrono::counter::Counter<'static>;
type FaultSign = limen_server::basis::sign::Sign<'static, 1, Occupancy>;
static mut COUNTER: MaybeUninit<PeerCounter> = MaybeUninit::uninit();
static mut SIGN: MaybeUninit<FaultSign> = MaybeUninit::uninit();
pub(super) fn fault_clock() -> &'static metal::chrono::treaty::Clock {
    unsafe { (&*(&raw const COUNTER)).assume_init_ref() }.clock()
}
pub(super) fn fault_sign() -> &'static FaultSign {
    unsafe { (&*(&raw const SIGN)).assume_init_ref() }
}
static mut PEER_CONTROL: MaybeUninit<LocalContext<'static>> = MaybeUninit::uninit();
static mut PEER_CONTEXT: MaybeUninit<DeckSlot> = MaybeUninit::uninit();

pub(super) fn peer() -> usize {
    PEER.load(Relaxed)
}

pub(super) fn start_context(
    nest: &'static NestStorage,
    id: DeckId,
    firmware: core::ops::Range<usize>,
    address: PhysicalAddress,
) {
    issue(Work::StartContext(nest, id, firmware, address));
    await_flag(&DONE, "peer installed independent Context");
}

pub(super) fn check_private_fetch(id: DeckId, root: PhysicalAddress, address: u64) {
    issue(Work::PrivateFetch(id, root, address));
    await_flag(
        &DONE,
        "peer rejected the other Context's executable address",
    );
}

pub(super) fn run_fixed(input: super::fixed::Input) {
    issue(Work::Fixed(input));
    await_flag(&DONE, "peer retired its original Fixed Context");
}

pub(super) fn start_shared(input: super::shared::Peer) {
    issue(Work::Shared(input));
}

pub(super) fn finish_shared() {
    await_flag(&DONE, "peer returned its shared root installation");
}

pub(super) fn check_fault(context: DeckId, permit: ContextGrant) {
    issue(Work::Fault(context, permit));
    await_flag(&DONE, "peer checked original fault frames");
}

pub(super) fn fault_work(step: super::fault_delivery::Step) {
    issue(Work::FaultWork(step));
    await_flag(&DONE, "peer advanced captured fault");
}
pub(super) fn wait_work(step: waits::Step) {
    issue(Work::Wait(step));
    await_flag(&DONE, "peer advanced the shared Tock");
}
pub(super) fn run_pager(abandon: bool) {
    issue(Work::RamPager(abandon));
    await_flag(&DONE, "independent Pager Unit returned");
}
pub(super) fn run_projection() {
    issue(Work::Projection);
    await_flag(&DONE, "peer completed the original projection step");
}

pub(super) fn claim_context(nest: &'static NestStorage, id: DeckId) {
    issue(Work::ClaimContext(nest, id));
    await_flag(&DONE, "peer claimed original Context");
}

static INSTALLATION: TurnLock<Option<Binding>> = TurnLock::new(None);

pub(super) fn install_claimed(id: DeckId, physical: PhysicalAddress) -> Binding {
    issue(Work::InstallClaimed(id, physical));
    await_flag(&DONE, "original hart confirmed installed root");
    INSTALLATION
        .acquire(|original| original.take().unwrap())
        .unwrap()
}

pub(super) fn release_claimed(id: DeckId, physical: PhysicalAddress) {
    issue(Work::ReleaseClaimed(id, physical));
    await_flag(&DONE, "original hart began local withdrawal");
}

pub(super) fn probe_view_withdrawal(id: DeckId, permit: ContextGrant, physical: PhysicalAddress) {
    issue(Work::ProbeViewWithdrawal(id, permit, physical));
    await_flag(&DONE, "live View rejection and Room reuse");
}

fn read_withdrawal_view(_: &mut Current) -> u64 {
    unsafe { (super::view_withdrawal::ADDRESS as *const u64).read_volatile() }
}

#[inline(never)]
fn check_view_withdrawal(id: DeckId, permit: ContextGrant, physical: PhysicalAddress) {
    use metal::memory::mmu::internal::riscv64::context::Context;
    let expected = Context::paged(super::FORMAT, physical);
    let slot = resident_context();
    let original = slot.execution_binding(id).unwrap();
    assert_eq!(Context::current(), expected);
    assert_eq!(
        slot.begin_withdrawal(id, Fast),
        Err(limen_server::basis::nest::Error::Busy)
    );
    assert_eq!(Context::current(), expected);
    limen_server::verification::check_unchanged_binding(
        original,
        slot.execution_binding(id).unwrap(),
    );

    // Both prepaid Room positions are still usable, and one can be reused
    // after the two original Occupancies have settled.
    let execution = execution();
    for count in [2, 1] {
        let mut pending = [None; 2];
        for position in pending.iter_mut().take(count) {
            let unit = unsafe {
                limen_server::cross::founding::create_with_deck_permit(
                    &execution.units,
                    read_withdrawal_view,
                    original,
                    permit,
                    None,
                )
            }
            .unwrap();
            admission::submit(&execution.units, &execution.room, unit).unwrap();
            *position = Some(unit);
        }
        for _ in 0..count {
            let occupancy = occupancy_entry::enter(
                &execution.units,
                &execution.room,
                &execution.dispatchers,
                execution.terminal,
            )
            .unwrap()
            .unwrap();
            let unit = occupancy.unit();
            pending
                .iter_mut()
                .find(|position| **position == Some(unit))
                .unwrap()
                .take();
            occupancy_leave::vacate(
                &execution.units,
                &execution.room,
                &execution.dispatchers,
                occupancy,
            )
            .unwrap();
            ending::finish_end(&execution.units, &execution.room, unit).unwrap();
            assert_eq!(
                execution.units.reap(unit),
                Ok(End::Returned {
                    value: super::view_withdrawal::VALUE
                })
            );
        }
        assert!(pending.iter().all(Option::is_none));
    }
    assert_eq!(Context::current(), expected);
}

#[inline(never)]
fn confirm_claimed(id: DeckId, physical: PhysicalAddress) {
    use metal::memory::mmu::internal::riscv64::context::Context;
    let slot = resident_context();
    assert!((0..8).any(|_| unsafe { slot.advance(id, Fast) }.unwrap() == CpuProgress::Installed));
    assert_eq!(Context::current(), Context::paged(super::FORMAT, physical));
    assert_eq!(
        unsafe { (super::ALIAS as *const u64).read_volatile() },
        super::WITNESS.0[0]
    );
    let binding = slot.execution_binding(id).unwrap();
    INSTALLATION
        .acquire(|original| assert!(original.replace(binding).is_none()))
        .unwrap();
}

#[inline(never)]
fn start_claimed_withdrawal(id: DeckId, physical: PhysicalAddress) {
    use metal::memory::mmu::internal::riscv64::context::Context;
    let slot = resident_context();
    slot.begin_withdrawal(id, Fast).unwrap();
    assert!(matches!(
        slot.execution_binding(id),
        Err(limen_server::basis::nest::Error::State)
    ));
    assert_eq!(Context::current(), Context::paged(super::FORMAT, physical));
}

pub(super) fn close_installation(
    nest: &'static NestStorage,
    id: DeckId,
    close: ContextGrant,
    claim_first: bool,
) {
    issue(Work::CloseInstallation(nest, id, close, claim_first));
    await_flag(&DONE, "original installation claim settled after close");
}

pub(super) fn check_closed_qualification(nest: &'static NestStorage, id: DeckId) {
    issue(Work::ClosedQualification(nest, id));
    await_flag(&DONE, "qualification alone denied original installation");
}

pub(super) fn withdraw_context(id: DeckId) {
    issue(Work::WithdrawContext(id));
    await_flag(&DONE, "peer returned independent Context");
}

fn install_context(
    nest: &'static NestStorage,
    id: DeckId,
    firmware: core::ops::Range<usize>,
    address: PhysicalAddress,
) {
    use metal::{
        description::treaty::devicetree::DeviceTree,
        memory::mmu::internal::riscv64::{
            context::Context, description::RiscvMmu, installation::admit_context,
        },
        processor::treaty::RiscvCpus,
    };
    // The boot owner retains the original firmware bytes throughout all
    // peer operations and both working trees cover the same stable image.
    let bytes = unsafe { core::slice::from_raw_parts(firmware.start as *const u8, firmware.len()) };
    let tree = DeviceTree::new(bytes).unwrap();
    let cpus = RiscvCpus::read(&tree).unwrap().unwrap();
    let source = RiscvTimebase::describe(&tree).unwrap().unwrap();
    let counter =
        unsafe { PeerCounter::admit::<guest::CounterRegister>(source, peer() as u64) }.unwrap();
    unsafe {
        (&mut *(&raw mut COUNTER)).write(counter);
        (&mut *(&raw mut SIGN)).write(FaultSign::new(fault_clock()));
    }
    let cpu = cpus.cpu(peer() as u64).unwrap();
    let control = unsafe { admit_context(RiscvMmu::describe(&cpu).unwrap().unwrap()) }.unwrap();
    let control = unsafe { (&mut *(&raw mut PEER_CONTROL)).write(control) };
    static mut PEER_EFFECTS: limen_server::cross::custody::internal::Effects<1> =
        limen_server::cross::custody::internal::Effects::new();
    let effects = unsafe { &mut *(&raw mut PEER_EFFECTS) };
    let slot = unsafe { (&mut *(&raw mut PEER_CONTEXT)).write(DeckSlot::new(control, effects)) };
    slot.claim(nest, id, &super::PEER_SOURCE).unwrap();
    assert!(matches!(
        slot.claim(nest, id, &super::PEER_SOURCE),
        Err(limen_server::basis::nest::Error::Busy)
    ));
    assert!((0..8).any(|_| unsafe { slot.advance(id, Fast) }.unwrap() == CpuProgress::Installed));
    assert_eq!(Context::current(), Context::paged(super::FORMAT, address));
    assert_eq!(
        unsafe { (super::ALIAS as *const u64).read_volatile() },
        super::WITNESS.0[0]
    );
}

pub(super) fn resident_context() -> &'static DeckSlot {
    unsafe { (&*(&raw const PEER_CONTEXT)).assume_init_ref() }
}

use limen_server::basis::unit::UnitId;
static ENDING_UNIT: TurnLock<Option<UnitId>> = TurnLock::new(None);

type ContextGrant = limen_server::basis::pend::HoldingAccess<limen_server::basis::nest::DeckPermit>;
#[derive(Clone, Copy)]
pub(super) struct UnitGrants {
    pub id: DeckId,
    pub other: limen_server::cross::custody::internal::Binding,
    pub bind: ContextGrant,
    pub inspect: ContextGrant,
    pub revoked: ContextGrant,
}

pub(super) fn start_ending_unit(grants: UnitGrants) -> UnitId {
    issue(Work::EndContextUnit(grants));
    await_flag(&ENDING, "actual additional Context Unit reached Ending");
    ENDING_UNIT.acquire(|unit| unit.take().unwrap()).unwrap()
}

pub(super) fn finish_ending_unit() {
    FINALIZE.store(true, Release);
    await_flag(&DONE, "original additional Context Unit reached Ended");
}

pub(super) fn deny_new_unit(context: DeckId, expected: limen_server::basis::nest::Error) {
    let result = unsafe {
        limen_server::cross::founding::create_in_cpu_deck(
            &execution().units,
            read_context,
            resident_context(),
            context,
            None,
        )
    };
    assert_eq!(result, Err(FoundingError::Nest(expected)));
}

fn read_context(current: &mut Current) -> u64 {
    assert_eq!(current.processor(), peer());
    let first = unsafe { (super::ALIAS as *const u64).read_volatile() };
    current.yield_now().unwrap();
    assert_eq!(current.processor(), peer());
    assert_eq!(
        unsafe { (super::ALIAS as *const u64).read_volatile() },
        first
    );
    first
}

fn end_context_unit(grants: UnitGrants) {
    let id = grants.id;
    let execution = execution();
    let slot = resident_context();
    let native = slot.execution_binding(id).unwrap();
    let publish = |binding, permit| unsafe {
        limen_server::cross::founding::create_with_deck_permit(
            &execution.units,
            read_context,
            binding,
            permit,
            None,
        )
    };
    use limen_server::basis::{nest::Error as NestError, pend::Error as PendError};
    assert_eq!(
        publish(native, grants.inspect),
        Err(FoundingError::Nest(NestError::Scope))
    );
    assert_eq!(
        publish(grants.other, grants.bind),
        Err(FoundingError::Nest(NestError::Scope))
    );
    assert_eq!(
        publish(native, grants.revoked),
        Err(FoundingError::Nest(NestError::Pend(PendError::Revoked)))
    );
    let unit = publish(native, grants.bind).unwrap();
    assert_eq!(execution.units.deck(unit), Ok(Some(id)));
    assert_eq!(slot.begin_withdrawal(id, Fast), Err(NestError::Busy));
    admission::submit(&execution.units, &execution.room, unit).unwrap();
    let occupancy = occupancy_entry::enter(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
    )
    .unwrap()
    .unwrap();
    assert_eq!(occupancy.unit(), unit);
    assert_eq!(execution.units.lifecycle(unit), Ok(Lifecycle::Living));
    occupancy_leave::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        occupancy,
    )
    .unwrap();
    let occupancy = occupancy_entry::enter(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
    )
    .unwrap()
    .unwrap();
    assert_eq!(occupancy.unit(), unit);
    assert_eq!(execution.units.lifecycle(unit), Ok(Lifecycle::Ending));
    ENDING_UNIT
        .acquire(|pending| *pending = Some(unit))
        .unwrap();
    ENDING.store(true, Release);
    await_flag(&FINALIZE, "close won before original Ended commit");
    assert_eq!(unsafe { slot.advance(id, Fast) }, Ok(CpuProgress::Pending));
    assert_eq!(
        publish(native, grants.bind),
        Err(FoundingError::Nest(NestError::Pend(PendError::Revoked)))
    );
    assert_eq!(
        unsafe {
            limen_server::cross::founding::create_in_cpu_deck(
                &execution.units,
                read_context,
                slot,
                id,
                None,
            )
        },
        Err(FoundingError::Nest(limen_server::basis::nest::Error::Shut))
    );
    occupancy_leave::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        occupancy,
    )
    .unwrap();
    ending::finish_end(&execution.units, &execution.room, unit).unwrap();
    assert_eq!(
        execution.units.reap(unit),
        Ok(End::Returned {
            value: super::WITNESS.0[0]
        })
    );
    write("PASS unit-bind exact-context=1 wrong-right=1 revoked-ancestor=1 accepted-settled=1\n");
    write(
        "PASS nest-context-unit exact-binding=1 native-entry=1 yield-resume=1 closing-denied=1 retained-to-ended=1\n",
    );
}

fn return_context(id: DeckId) {
    use metal::memory::mmu::internal::riscv64::context::Context;
    let slot = unsafe { (&*(&raw const PEER_CONTEXT)).assume_init_ref() };
    assert!((0..8).any(|_| unsafe { slot.advance(id, Fast) }.unwrap() == CpuProgress::Returned));
    assert_eq!(Context::current(), Some(Context::BARE));
    assert_eq!(
        unsafe { slot.advance(id, Fast) },
        Err(limen_server::basis::nest::Error::Gone)
    );
}

enum Work {
    RamPager(bool),
    Shared(super::shared::Peer),
    Fixed(super::fixed::Input),
    DistinctStart(FrozenRoot, core::ops::Range<usize>, super::distinct::Domain),
    DistinctMap(super::distinct::Peer),
    DistinctClose(&'static PendPool<NestReserve>),
    Projection,
    FaultWork(super::fault_delivery::Step),
    Wait(waits::Step),
    Fault(DeckId, ContextGrant),
    PrivateFetch(DeckId, PhysicalAddress, u64),
    EndContextUnit(UnitGrants),
    StartContext(
        &'static NestStorage,
        DeckId,
        core::ops::Range<usize>,
        PhysicalAddress,
    ),
    WithdrawContext(DeckId),
    ClaimContext(&'static NestStorage, DeckId),
    InstallClaimed(DeckId, PhysicalAddress),
    ReleaseClaimed(DeckId, PhysicalAddress),
    ProbeViewWithdrawal(DeckId, ContextGrant, PhysicalAddress),
    CloseInstallation(&'static NestStorage, DeckId, ContextGrant, bool),
    ClosedQualification(&'static NestStorage, DeckId),
    UseRoot(FrozenRoot, PhysicalAddress, core::ops::Range<usize>),
    RootRoundTrip,
    PeerUnitSwitch,
    HoldPool(&'static CagePool),
    HoldPendPool(&'static RecordPool),
    HoldProjectionRetirement(&'static ViewRetirement, ViewId),
    Close(CageOwner),
    Supply(&'static CageOwner, &'static CagePool),
    Unit(UnitWork),
}

#[derive(Clone, Copy)]
struct UnitWork {
    context: DeckId,
    source: CageLocator,
    handle: LocalHandle,
    target: &'static CageOwner,
    receive: LocalReceive,
}

fn time() -> u64 {
    let tick;
    unsafe { asm!("rdtime {}", out(reg) tick, options(nostack, nomem)) };
    tick
}

fn await_flag(flag: &AtomicBool, label: &str) {
    await_condition(|| flag.load(Acquire), label);
}

#[track_caller]
pub(super) fn await_condition(mut complete: impl FnMut() -> bool, label: &str) {
    let start = time();
    while !complete() {
        assert!(
            time().wrapping_sub(start) < DEADLINE_TICKS.load(Relaxed),
            "{label}"
        );
        spin_loop();
    }
}

pub(super) fn execution() -> &'static Resident {
    unsafe { (&*(&raw const EXECUTION)).assume_init_ref() }
}

fn select_peer(boot: &Boot<'_>) -> usize {
    let peer = (0..2)
        .find(|processor| {
            *processor != boot.processor()
                && boot
                    .riscv_cpus()
                    .cpu(*processor as u64)
                    .is_some_and(|cpu| cpu.enabled())
        })
        .expect("a distinct enabled hart");
    PEER.store(peer, Relaxed);
    let tree = boot.device_tree_description().unwrap();
    let frequency = RiscvTimebase::describe(&tree).unwrap().unwrap().hertz();
    DEADLINE_TICKS.store(u64::from(frequency) * 10, Relaxed);
    peer
}

fn configure_stacks() -> &'static mut Stacks {
    // The first slot also joins the translated Projection admission in Debug.
    // The second pays for the Pager's nested Flat/Cell maintenance operations.
    let stacks = unsafe { &mut *(&raw mut STACKS) };
    let client = unsafe { &mut *(&raw mut CLIENT_STACK) };
    CLIENT_STACK_BASE.store(client.range().start, Relaxed);
    stacks.supply(0, client).ok().unwrap();
    stacks
        .supply(1, unsafe { &mut *(&raw mut PAGER_STACK) })
        .ok()
        .unwrap();
    stacks
}

pub(super) fn start<const VIEW_ONLY: bool>(boot: &mut Boot<'_>) {
    let peer = select_peer(boot);
    let dispatchers = unsafe { &mut *(&raw mut DISPATCHERS) };
    static mut OTHER_STACK: Stack<{ stack::DISPATCHER }> = Stack::new();
    let other = unsafe { &mut *(&raw mut OTHER_STACK) };
    let record = if VIEW_ONLY {
        dispatchers.supply(0, other).ok().unwrap();
        assert!(dispatchers.supply_minor(1, &VIEW_LAUNCH));
        &VIEW_LAUNCH
    } else {
        // The full owned-root peer exceeds 64 KiB in Debug with the nested
        // PLIC fixture. It claims the first independent slot on entry.
        static mut PEER_STACK: Stack<{ 128 * 1024 }> = Stack::new();
        dispatchers
            .supply(0, unsafe { &mut *(&raw mut PEER_STACK) })
            .ok()
            .unwrap();
        dispatchers.supply(1, other).ok().unwrap();
        &MINOR
    };
    let instance = Resident::new(
        boot.take_major().unwrap(),
        boot.terminal(),
        KernelProfile::Deck,
        configure_stacks(),
        unsafe { &mut *(&raw mut RECORDS) },
        unsafe { &mut *(&raw mut ADMISSIONS) },
        unsafe { &mut *(&raw mut PARTICIPANTS) },
        dispatchers,
    )
    .map_err(|failure| failure.reason)
    .unwrap();
    launch(boot, peer, record, minor::<VIEW_ONLY>, instance);
}

pub(super) fn start_high<const BYTES: usize>(
    boot: &mut Boot<'_>,
    target: Binding,
    stack: &'static mut Stack<BYTES>,
) {
    let peer = select_peer(boot);
    let records = unsafe { &mut *(&raw mut DISPATCHERS) };
    static mut SECOND: metal::processor::treaty::Stack<
        { metal::processor::treaty::stack::DISPATCHER },
    > = metal::processor::treaty::Stack::new();
    records
        .supply(1, unsafe { &mut *(&raw mut SECOND) })
        .ok()
        .unwrap();
    records.supply(0, stack).ok().unwrap();
    let terminal = boot.terminal();
    let (units, room, dispatchers) = participation::establishment::establish_in(
        boot.take_major().unwrap(),
        target,
        configure_stacks(),
        unsafe { &mut *(&raw mut RECORDS) },
        unsafe { &mut *(&raw mut ADMISSIONS) },
        unsafe { &mut *(&raw mut PARTICIPANTS) },
        records,
    )
    .map_err(|failure| failure.reason)
    .unwrap();
    launch(
        boot,
        peer,
        &MINOR,
        super::peer_unit::start_high,
        Resident {
            units,
            room,
            dispatchers,
            terminal,
        },
    );
}

fn launch(
    boot: &Boot<'_>,
    peer: usize,
    record: &'static LaunchRecord,
    entry: fn(usize, usize) -> !,
    instance: Resident,
) {
    unsafe { (&mut *(&raw mut EXECUTION)).write(instance) };
    let mut startup = Startup::Sbi(
        boot.sbi_services()
            .hart_state_management()
            .unwrap()
            .unwrap(),
    );
    unsafe { record.start(peer, entry, 0, &mut startup) }.unwrap();
}

fn minor<const VIEW_ONLY: bool>(processor: usize, _: usize) -> ! {
    assert_eq!(processor, PEER.load(Relaxed));
    let execution = execution();
    let entry = if VIEW_ONLY {
        execution.check_launch(&VIEW_LAUNCH);
        &VIEW_RUNTIME
    } else {
        &RUNTIME
    };
    unsafe { execution.dispatchers.run(entry) }.expect("original peer dispatcher")
}

fn issue(work: Work) {
    STARTED.store(false, Relaxed);
    PROCEED.store(false, Relaxed);
    ENDING.store(false, Relaxed);
    FINALIZE.store(false, Relaxed);
    DONE.store(false, Relaxed);
    WORK.acquire(|slot| assert!(slot.replace(work).is_none()))
        .unwrap();
    REQUEST.store(true, Release);
}

fn dispatch<const VIEW_ONLY: bool>(_: &'static ()) -> ! {
    let execution = execution();
    if VIEW_ONLY {
        execution.check_peer_dispatcher(&VIEW_LAUNCH, peer());
    }
    participation::attach(&execution.room, &execution.dispatchers).unwrap();
    loop {
        if !REQUEST.swap(false, Acquire) {
            spin_loop();
            continue;
        }
        let work = WORK.acquire(|slot| slot.take().unwrap()).unwrap();
        match work {
            Work::Fixed(input) => super::fixed::on_peer(input, execution),
            Work::Shared(input) => super::shared::on_peer(input, execution),
            Work::StartContext(nest, id, firmware, address) => {
                install_context(nest, id, firmware, address)
            }
            Work::Fault(context, permit) => {
                super::fault::check(execution, resident_context(), context, permit)
            }
            Work::FaultWork(step) => {
                super::fault_delivery::on_peer(execution, resident_context(), step)
            }
            Work::Wait(step) => waits::on_peer(execution, resident_context(), step),
            Work::RamPager(abandon) => {
                super::mapping::flat_recoverable::ram_pager::schedule(execution, abandon)
            }
            Work::Projection => super::projections::on_peer(resident_context()),
            Work::PrivateFetch(id, root, address) => {
                use metal::memory::mmu::internal::riscv64::context::Context;
                assert_eq!(
                    unsafe { resident_context().advance(id, Fast) },
                    Ok(CpuProgress::Installed)
                );
                assert_eq!(Context::current(), Context::paged(super::FORMAT, root));
                unsafe { super::mapping::image::expect_fetch_fault(address) };
                assert_eq!(
                    unsafe { (super::ALIAS as *const u64).read_volatile() },
                    super::WITNESS.0[0]
                );
                assert_eq!(Context::current(), Context::paged(super::FORMAT, root));
            }
            Work::ClaimContext(nest, id) => {
                let slot = unsafe { (&*(&raw const PEER_CONTEXT)).assume_init_ref() };
                slot.claim(nest, id, &super::PEER_SOURCE).unwrap();
                // Bind the original control, then let the parent close before install.
                assert_eq!(unsafe { slot.advance(id, Fast) }, Ok(CpuProgress::Pending));
            }
            Work::InstallClaimed(id, physical) => confirm_claimed(id, physical),
            Work::ReleaseClaimed(id, physical) => start_claimed_withdrawal(id, physical),
            Work::ProbeViewWithdrawal(id, permit, physical) if VIEW_ONLY => {
                check_view_withdrawal(id, permit, physical);
            }
            Work::ProbeViewWithdrawal(..) => unreachable!("isolated View withdrawal fixture"),
            Work::CloseInstallation(nest, id, close, claim_first) => {
                use metal::memory::mmu::internal::riscv64::context::Context;
                let previous = Context::current();
                let slot = resident_context();
                slot.claim(nest, id, &super::PEER_SOURCE).unwrap();
                unsafe {
                    limen_server::verification::close_installation(
                        nest,
                        slot,
                        id,
                        close,
                        claim_first,
                    )
                };
                assert_eq!(Context::current(), previous);
            }
            Work::ClosedQualification(nest, id) => {
                use metal::memory::mmu::internal::riscv64::context::Context;
                let previous = Context::current();
                limen_server::verification::check_closed_qualification(
                    nest,
                    resident_context(),
                    id,
                );
                assert_eq!(Context::current(), previous);
            }
            Work::WithdrawContext(id) => return_context(id),
            Work::EndContextUnit(id) => end_context_unit(id),
            Work::UseRoot(root, physical, firmware) => use_root(root, physical, firmware),
            Work::PeerUnitSwitch if crate::PEER_UNIT_SWITCH => super::peer_unit::run(execution),
            Work::PeerUnitSwitch => unreachable!("peer Unit switch is an isolated guest"),
            Work::RootRoundTrip => {
                let stack = execution.dispatchers.resident_stack_range().unwrap();
                super::round_trip::on_resident_stack(stack);
            }
            Work::DistinctStart(root, firmware, domain) => {
                super::distinct::start(root, firmware, domain)
            }
            Work::DistinctMap(test) => super::distinct::map_peer(test),
            Work::DistinctClose(supply) => super::distinct::close(supply),
            Work::HoldPool(pool) => hold_pool(pool),
            Work::HoldPendPool(pool) => hold_pool(pool),
            Work::HoldProjectionRetirement(receipt, id) => {
                receipt.with_pending_retirement_held(id, || {
                    STARTED.store(true, Release);
                    await_flag(&PROCEED, "release Projection retirement receipt");
                });
            }
            Work::Close(owner) => {
                owner.begin_close().unwrap();
                // Discard the original caller and omit a completion notification.
                continue;
            }
            Work::Supply(owner, pool) => {
                STARTED.store(true, Release);
                await_flag(&PROCEED, "race supply with close");
                let result = owner.supply(pool, Slow);
                SUPPLIED
                    .acquire(|slot| assert!(slot.replace(result).is_none()))
                    .unwrap();
            }
            Work::Unit(input) => {
                UNIT.acquire(|slot| assert!(slot.replace(input).is_none()))
                    .unwrap();
                let unit = unsafe {
                    limen_server::cross::founding::create_in_cpu_deck(
                        &execution.units,
                        prepare_on_peer,
                        resident_context(),
                        input.context,
                        Some(input.source),
                    )
                }
                .unwrap();
                admission::submit(&execution.units, &execution.room, unit).unwrap();
                let occupancy = occupancy_entry::enter(
                    &execution.units,
                    &execution.room,
                    &execution.dispatchers,
                    execution.terminal,
                )
                .unwrap()
                .unwrap();
                assert_eq!(occupancy.unit(), unit);
                assert_eq!(execution.units.lifecycle(unit), Ok(Lifecycle::Ending));
                ENDING.store(true, Release);
                await_flag(&FINALIZE, "verify Ending before binding settlement");
                occupancy_leave::vacate(
                    &execution.units,
                    &execution.room,
                    &execution.dispatchers,
                    occupancy,
                )
                .unwrap();
                ending::finish_end(&execution.units, &execution.room, unit).unwrap();
                assert_eq!(execution.units.reap(unit), Ok(End::Returned { value: 67 }));
            }
        }
        DONE.store(true, Release);
    }
}

fn hold_pool<T>(pool: &Pool<'_, T>) {
    let mut work = TurnWorkspace::<1>::new();
    let mut plan = work.plan();
    pool.plan(&mut plan).unwrap();
    plan.acquire(Slow, |_| {
        STARTED.store(true, Release);
        await_flag(&PROCEED, "unlock real Pool");
    })
    .unwrap();
}

pub(super) fn with_pend_pool_held(pool: &'static RecordPool, witness: impl FnOnce()) {
    issue(Work::HoldPendPool(pool));
    await_flag(&STARTED, "peer holds original Pend Pool");
    witness();
    PROCEED.store(true, Release);
    await_flag(&DONE, "settle contended Pend Pool");
}

pub(super) fn with_projection_retirement_held(
    receipt: &'static ViewRetirement,
    id: ViewId,
    witness: impl FnOnce(),
) {
    issue(Work::HoldProjectionRetirement(receipt, id));
    await_flag(
        &STARTED,
        "peer holds original Projection retirement receipt",
    );
    witness();
    PROCEED.store(true, Release);
    await_flag(&DONE, "peer released Projection retirement receipt");
}

fn prepare_on_peer(current: &mut Current) -> u64 {
    assert_eq!(current.processor(), PEER.load(Relaxed));
    let input = UNIT.acquire(|slot| slot.take().unwrap()).unwrap();
    let source = current.cage_source().unwrap().unwrap();
    let prepared = core::array::from_fn(|_| {
        ReserveDelivery::prepare((source, input.handle), input.target, input.receive).unwrap()
    });
    PREPARED
        .acquire(|slot| assert!(slot.replace(prepared).is_none()))
        .unwrap();
    STARTED.store(true, Release);
    await_flag(&PROCEED, "allow source Unit to return");
    67
}

pub(super) fn check_unit_commit(
    owner: &Custody<'_, '_>,
    window: InternalRange,
    context: DeckId,
    supply: &'static PendPool<NestReserve>,
) {
    let issuer = &owner.reserve_issuer();
    let source = SOURCE.create().unwrap();
    let target = unsafe { (&mut *(&raw mut TARGET_OWNER)).write(TARGET.create().unwrap()) };
    let (root, _) = issuer
        .issue_reserve(
            RootSupply::new(supply, &ROOT),
            limen_server::basis::nest::logical_range(window),
            Fast,
        )
        .unwrap();
    let mut holding = root;
    let mut chain = [root; PATH.len()];
    for (slot, child) in PATH.iter().zip(&mut chain) {
        (holding, _) = issuer
            .derive_reserve(
                holding,
                supply,
                slot,
                limen_server::basis::nest::logical_range(window),
                Fast,
            )
            .unwrap();
        *child = holding;
    }
    for order in 0..10 {
        let original = source.reserve().unwrap();
        let handle = share_reserve_to_cage(issuer, holding, &source, original, Fast).unwrap();
        let receive = target.reserve().unwrap();
        issue(Work::Unit(UnitWork {
            context,
            source: source.reference(),
            handle,
            target,
            receive,
        }));
        await_flag(
            &STARTED,
            "source Unit prepared an exact operation on the other hart",
        );
        let [prepared, replay] = PREPARED.acquire(|slot| slot.take().unwrap()).unwrap();
        if order != 0 {
            PROCEED.store(true, Release);
        }
        if order == 1 {
            await_flag(&ENDING, "source end wins before commit");
        }

        // Commit runs on the hart with this Nest installed, while the peer's
        // ordinary Unit can enter Ending on its own dispatcher. Slow waits
        // for the actual Unit lock before either operation changes anything.
        let result = prepared.transfer(issuer, Slow);
        if order == 0 {
            PROCEED.store(true, Release);
            assert!(result.is_ok(), "{result:?}");
        }
        if order == 1 {
            assert_eq!(
                result,
                Err(DeliveryError::Source(SourceError::Unit(
                    limen_server::basis::unit::Error::NotLive
                )))
            );
        }
        await_flag(&ENDING, "observe peer's actual Ending state");
        let access = CageSource::from_owner(&source);
        match result {
            Ok(installed) => {
                assert_eq!(target.receipts().result(receive), Ok(Some(installed)));
                assert_eq!(
                    access.release(handle, Fast),
                    Err(SourceError::Cage(cage::Error::StaleHandle))
                );
                CageSource::from_owner(target)
                    .release(installed, Fast)
                    .unwrap();
            }
            Err(DeliveryError::Source(SourceError::Unit(
                limen_server::basis::unit::Error::NotLive,
            ))) => {
                assert_eq!(target.receipts().result(receive), Ok(None));
                target.receipts().cancel(receive).unwrap();
                access.release(handle, Fast).unwrap();
            }
            other => panic!("unexpected commit result: {other:?}"),
        }
        FINALIZE.store(true, Release);
        await_flag(&DONE, "retire original binding");
        assert_eq!(
            replay.transfer(issuer, Slow),
            Err(DeliveryError::Source(SourceError::Unit(
                limen_server::basis::unit::Error::Gone
            )))
        );
        target.receipts().forget(receive).unwrap();
        source.receipts().forget(original).unwrap();
        holding
            .with_borrow(Fast, |borrow| {
                assert_eq!(borrow.observe().unwrap().holdings, 1)
            })
            .unwrap();
    }
    for holding in chain.into_iter().rev() {
        holding.release().unwrap();
        reserve_authority::child(supply, holding.pend_id())
            .reclaim(Fast)
            .unwrap();
    }
    root.release().unwrap();
    reserve_authority::root(owner, supply, root.pend_id())
        .reclaim(Fast)
        .unwrap();
    source.begin_close().unwrap();
    target.begin_close().unwrap();
    retire(&SOURCE, 8);
    retire(&TARGET, 8);
    write(
        "PASS pend-cage-smp harts=2 depth=4 commit-first=1 ending-first=1 concurrent=8 holdings=exact\n",
    );
}

fn retire(storage: &'static CageStorage, positions: usize) {
    let recovered = storage.resume_close().unwrap().unwrap();
    for _ in 0..positions {
        assert_eq!(recovered.advance_close(Fast), Ok(CloseProgress::Pending));
    }
    assert_eq!(recovered.advance_close(Fast), Ok(CloseProgress::Retired));
    assert_eq!(recovered.advance_close(Fast), Err(cage::Error::Gone));
}

pub(super) fn check_pool(boot: &Boot<'_>) {
    let mut material = None;
    let mut allowance = None;
    let mut receipt = None;
    let (pool, group, allocator) = unsafe {
        install_at(
            boot,
            POOL_BASE,
            &mut *(&raw mut GROUPS),
            &mut material,
            &mut allowance,
            &mut receipt,
        )
    };
    let pool = unsafe { (&mut *(&raw mut POOL)).write(pool) };
    let original = pool.supply(group).unwrap();
    let initial = pool.capacity().unwrap();

    let cage = FIRST_CAGE.create().unwrap();
    let exact = cage.reference();
    issue(Work::HoldPool(pool));
    await_flag(&STARTED, "peer holds original Pool");
    assert_eq!(
        cage.supply(pool, Fast),
        Err(cage::Error::Acquire(TurnAcquireError::Busy))
    );
    let mut receipts = [None; 4];
    for entry in &mut receipts {
        *entry = Some(cage.reserve().unwrap());
    }
    assert_eq!(cage.reserve(), Err(cage::Error::Capacity));
    let observer = cage.receipts();
    for receipt in receipts.into_iter().flatten() {
        observer.cancel(receipt).unwrap();
        observer.forget(receipt).unwrap();
    }
    cage.begin_close().unwrap();
    PROCEED.store(true, Release);
    await_flag(&DONE, "release Pool after close won");
    assert_eq!(cage.supply(pool, Fast), Err(cage::Error::Shutting));
    assert_eq!(pool.capacity().unwrap(), initial);
    retire(&FIRST_CAGE, 8);
    assert_eq!(exact.counts(), Err(cage::Error::Gone));

    let cage = SECOND_CAGE.create().unwrap();
    let exact = cage.reference();
    cage.supply(pool, Fast).unwrap();
    assert_eq!(pool.capacity().unwrap().free + 1, initial.free);
    issue(Work::Close(cage));
    let start = time();
    let close = loop {
        if let Some(close) = SECOND_CAGE.resume_close().unwrap() {
            break close;
        }
        assert!(time().wrapping_sub(start) < DEADLINE_TICKS.load(Relaxed));
    };
    assert!(!DONE.load(Acquire));
    for _ in 0..12 {
        assert_eq!(close.advance_close(Fast), Ok(CloseProgress::Pending));
    }
    issue(Work::HoldPool(pool));
    await_flag(&STARTED, "peer blocks return of supplied segment");
    assert_eq!(
        close.advance_close(Fast),
        Err(cage::Error::Acquire(TurnAcquireError::Busy))
    );
    assert_eq!(exact.counts(), Ok((0, 0)));
    PROCEED.store(true, Release);
    await_flag(&DONE, "retry original return after Busy");
    assert_eq!(pool.capacity().unwrap().free + 1, initial.free);
    retire(&SECOND_CAGE, 0);
    assert_eq!(close.advance_close(Fast), Err(cage::Error::Gone));
    assert_eq!(pool.capacity().unwrap(), initial);

    let racing = unsafe { (&mut *(&raw mut RACING_OWNER)).write(RACING_CAGE.create().unwrap()) };
    issue(Work::Supply(racing, pool));
    await_flag(&STARTED, "peer approaches actual supply");
    PROCEED.store(true, Release);
    racing.begin_close().unwrap();
    await_flag(&DONE, "both competing harts have settled");
    let positions = match SUPPLIED.acquire(|slot| slot.take().unwrap()).unwrap() {
        Ok(()) => {
            assert_eq!(pool.capacity().unwrap().free + 1, initial.free);
            12
        }
        Err(cage::Error::Shutting) => {
            assert_eq!(pool.capacity().unwrap(), initial);
            8
        }
        other => panic!("unexpected supply result: {other:?}"),
    };
    retire(&RACING_CAGE, positions);
    assert_eq!(pool.capacity().unwrap(), initial);

    let allowance = allowance.as_ref().unwrap();
    assert_eq!(allowance.balance().unwrap().occupied().get(), PAGE as u64);
    assert_eq!(pool.shut(group), Ok(group_extent_at(POOL_BASE)));
    unsafe { pool.begin_return(group, Fast) }.unwrap();
    let Retirement::Returning(recovered) = pool.retirement(&mut 0, 1).unwrap() else {
        panic!("original retiring Pool work is no longer discoverable")
    };
    let refund = allocator.finish_return(original.retirement, Fast).unwrap();
    assert_eq!(refund.allocation, original.allocation);
    assert_eq!(pool.finish_return(recovered, Fast), Ok(refund));
    assert_eq!(pool.finish_return(recovered, Fast), Ok(refund));
    assert_eq!(pool.capacity().unwrap().bytes, 0);
    assert_eq!(allowance.balance().unwrap().occupied().get(), 0);
    receipt.as_ref().unwrap().acknowledge(pool).unwrap();
    assert_eq!(pool.finish_return(recovered, Fast), Err(pool::Error::Stale));
    write(
        "PASS cage-pool-smp supply-busy=1 close-first=1 supply-first=1 concurrent=1 return-busy=1 no-notify=1 physical-refund=1\n",
    );
}
