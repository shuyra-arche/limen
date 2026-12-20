//! Local Internal Nest lifetime joined to actual Unit/Room/native continuation.
use limen_server::cross::admission;
use limen_server::cross::admission::Error as AdmissionError;
use limen_server::cross::continuation::ending;
use limen_server::cross::continuation::ending::Error as EndingError;
use limen_server::cross::continuation::{Current, KernelBinding};
use limen_server::cross::custody::internal::Custody;
use limen_server::cross::founding::Error as FoundingError;
use limen_server::cross::occupancy::entry as occupancy_entry;
use limen_server::cross::occupancy::leave as occupancy_leave;
use limen_server::cross::participation;
#[cfg(target_arch = "aarch64")]
use metal_aarch64::mmu::format::Descriptors;
#[cfg(target_arch = "x86_64")]
use metal_x86_64::mmu::format::Descriptors;

use core::{
    arch::asm,
    cell::RefCell,
    mem::MaybeUninit,
    ptr::{self, NonNull},
    sync::atomic::{AtomicUsize, Ordering},
};
use guest::execution::Resident;
use limen_server::basis::mapping::{DeckClose, DeckPermit, DeckPublication};
use limen_server::basis::mapping::{DeckStorage, ViewStorage};
use limen_server::basis::unit::KernelProfile;
use limen_server::cross::holding::{CageSource, SourceError};
use limen_server::cross::span::{
    Error as DeliveryError, ReserveDelivery, share_reserve_to_cage, transfer_reserve_to_cage,
};
use metal::memory::mmu::internal::{Usage, map_leaf, read_private};
use metal::model::{InternalAddress, InternalRange, PhysicalAddress, PhysicalRange};
use metal::processor::treaty::{ProcessorId, RuntimeEntry};
use uefi::Status;
use {
    limen_server::{
        basis::{
            cage::{
                self, CageOwner, CageStorage, Cancel, CloseProgress, LocalHandle, LocalReceive,
            },
            mapping::{
                self, MemoStorage, NestId, NestReserve, NestStorage, Phase, Progress, SpanPhase,
                SpanStorage,
            },
            material::table::{CellPage, TableError},
            pend::{self, HoldingAccess, HoldingSlot, PendId, PendPool, RootSupply},
            room::{Admissions, Occupancy, Participants},
            unit::{End, Lifecycle, Stacks, UnitId, UnitRecord},
        },
        entry::boot::{Boot, Condition, Retirement},
        utils::sync::treaty::{TurnLock, TurnMode::Fast},
    },
    metal::{
        memory::mmu::{
            internal::x86_64::{context::Controls, format::Format, installation::admit_root},
            treaty::{LeafAccess, LocalContext, Memory},
        },
        processor::treaty::{Dispatchers, Stack, stack},
    },
};

#[path = "../../../basis/ordinary_ram/supply.rs"]
mod cell_supply;
#[path = "../../../basis/pend/supply.rs"]
mod pend_supply;
#[path = "../../../basis/pend/records.rs"]
mod records;
use limen_server::basis::hold::FlatPermit;
static mut FLAT_SUPPLY: pend_supply::Storage<FlatPermit> = pend_supply::Storage::new();
static mut RESERVE_SUPPLY: pend_supply::Storage<NestReserve> = pend_supply::Storage::new();
static mut DECK_SUPPLY: pend_supply::Storage<DeckPermit> = pend_supply::Storage::new();
static mut PUSH_SUPPLY: records::Storage<mapping::delivery::Push> = records::Storage::new();
static mut PULL_SUPPLY: records::Storage<mapping::delivery::Pull> = records::Storage::new();
#[path = "../../../metal/memory/mmu/internal/mapping.rs"]
mod mapping_tests;
#[path = "../material/memory.rs"]
mod memory;
#[path = "../../../metal/memory/mmu/internal/owned.rs"]
mod tree;
#[path = "../material/window.rs"]
mod window;

use tree::Tree;

static WINDOW: window::Window<{ tree::PAGES + 8 }> = window::Window::new();
static mut NEST: MaybeUninit<NestStorage> = MaybeUninit::uninit();
static mut SPANS: SpanStorage<2> = SpanStorage::new();
static mut MEMOS: MemoStorage<1> = MemoStorage::new();
static mut VIEWS: ViewStorage<1> = ViewStorage::new();
static mut DECKS: DeckStorage<1> = DeckStorage::new();
static mut MEMBERS: mapping::MemberStorage<3> = mapping::MemberStorage::new();
static ALIAS: AtomicUsize = AtomicUsize::new(0);
static mut CONTROL: MaybeUninit<LocalContext<'static>> = MaybeUninit::uninit();
static mut STACKS: Stacks = {
    static mut STORAGE: [Stack<{ stack::UNIT }>; 2] = [const { Stack::new() }; 2];
    Stacks::resident(unsafe { &mut *(&raw mut STORAGE) })
};
static mut RECORDS: [UnitRecord<KernelBinding>; 4] = [const { UnitRecord::EMPTY }; 4];
static mut ADMISSIONS: Admissions<2> = Admissions::new();
static mut PARTICIPANTS: Participants<1> = Participants::new();
static mut DISPATCHERS: Dispatchers<Occupancy, 1> = Dispatchers::new();
static mut DISPATCH_STACK: Stack<{ stack::DISPATCHER }> = Stack::new();
static mut EXECUTION: MaybeUninit<Resident> = MaybeUninit::uninit();
static PROBE_SPACE: CageStorage = CageStorage::new();
static PEER_SPACE: CageStorage = CageStorage::new();
static PROBE_ROOT: HoldingSlot<NestReserve> = HoldingSlot::new();
static RECEIPT_SPACE: CageStorage = CageStorage::new();
static RECEIPT_ROOT: HoldingSlot<NestReserve> = HoldingSlot::new();
static RECEIPT_WITNESS: TurnLock<Option<[LocalReceive; 2]>> = TurnLock::new(None);
static OPEN_RECEIPT_SPACE: CageStorage = CageStorage::new();
static OPEN_RECEIPT_ROOT: HoldingSlot<NestReserve> = HoldingSlot::new();
static OPEN_RECEIPT_CHILD: HoldingSlot<NestReserve> = HoldingSlot::new();
static OPEN_RECEIPTS: TurnLock<Option<[LocalReceive; 2]>> = TurnLock::new(None);
static mut PROBE: MaybeUninit<CloseProbe> = MaybeUninit::uninit();
static mut RUNTIME: MaybeUninit<RuntimeEntry<Initial>> = MaybeUninit::uninit();

#[repr(C, align(4096))]
struct Witness([u64; 512]);

static WITNESS: Witness = Witness([0x528c_4242_ace0_1234; 512]);

pub fn prepare() -> Result<(), Status> {
    WINDOW.prepare()
}

struct Installed {
    owner: Custody<'static, 'static>,
    tree: Tree,
    original: Controls,
    format: Format,
    pager: HoldingAccess<DeckPermit>,
    context: pend_supply::Funding<DeckPermit>,
    physical: PhysicalRange,
    base: u64,
    alias: u64,
}

struct Prepared {
    owner: Custody<'static, 'static>,
    tree: Tree,
    original: Controls,
    span: mapping::SpanId,
    reserve: pend_supply::Funding<NestReserve>,
}

struct Initial {
    processor: ProcessorId,
    owner: &'static RefCell<Custody<'static, 'static>>,
    tree: RefCell<Option<Tree>>,
    reserve: RefCell<Option<pend_supply::Funding<NestReserve>>>,
    original: Controls,
    id: NestId,
    span: mapping::SpanId,
    unit: UnitId,
    probe: UnitId,
    complete: fn() -> !,
}

impl Initial {
    fn reserve_supply(&self) -> &'static PendPool<NestReserve> {
        self.reserve.borrow().as_ref().unwrap().pend
    }
}

struct CloseProbe {
    owner: &'static RefCell<Custody<'static, 'static>>,
    space: CageOwner,
    peer: CageOwner,
    receipts: [LocalReceive; 3],
    pending: LocalReceive,
    handles: [LocalHandle; 3],
    peer_receive: LocalReceive,
    branch: PendId,
}

fn close_probe() -> &'static CloseProbe {
    unsafe { (&*(&raw const PROBE)).assume_init_ref() }
}

fn use_closing_space(current: &mut Current) -> u64 {
    let probe = close_probe();
    let source = current.cage_source().unwrap().unwrap();
    let transfer = transfer_reserve_to_cage(
        &probe.owner.borrow().reserve_issuer(),
        (source, probe.handles[0]),
        &probe.peer,
        probe.peer_receive,
        Fast,
    );
    assert_eq!(
        transfer,
        Err(DeliveryError::Cage(cage::Error::Pend(
            pend::Error::DistributionClosed
        )))
    );
    assert_eq!(probe.peer.receipts().result(probe.peer_receive), Ok(None));
    source.release(probe.handles[0], Fast).unwrap();
    source.release(probe.handles[1], Fast).unwrap();
    assert_eq!(
        source.release(probe.handles[1], Fast),
        Err(SourceError::Cage(cage::Error::StaleHandle))
    );
    assert_eq!(
        probe.space.receipts().result(probe.receipts[0]),
        Ok(Some(probe.handles[0]))
    );
    17
}

fn observe_receipts(current: &mut Current) -> u64 {
    let source = current.cage_source().unwrap().unwrap();
    let receipts = core::array::from_fn(|_| source.reserve_receive().unwrap());
    assert_eq!(source.receive_result(receipts[0]), Ok(None));
    RECEIPT_WITNESS
        .acquire(|stored| *stored = Some(receipts))
        .unwrap();
    current.yield_now().unwrap();
    let source = current.cage_source().unwrap().unwrap();
    assert!(matches!(source.receive_result(receipts[0]), Ok(Some(_))));
    assert_eq!(
        source.receive_result(receipts[1]),
        Err(SourceError::Cage(cage::Error::Cancelled))
    );
    18
}

fn reject_old_receipts(current: &mut Current) -> u64 {
    let source = current.cage_source().unwrap().unwrap();
    let previous = RECEIPT_WITNESS
        .acquire(|stored| stored.take().unwrap())
        .unwrap();
    for receipt in previous {
        let new = source.reserve_receive().unwrap();
        assert_ne!(new, receipt);
        assert_eq!(
            source.receive_result(receipt),
            Err(SourceError::Cage(cage::Error::StaleReceive))
        );
        assert_eq!(
            source.forget_receive(receipt),
            Err(SourceError::Cage(cage::Error::StaleReceive))
        );
        assert_eq!(source.receive_result(new), Ok(None));
        assert_eq!(
            source.forget_receive(new),
            Err(SourceError::Cage(cage::Error::Pending))
        );
        assert_eq!(source.cancel_receive(new), Ok(Cancel::Cancelled));
        assert_eq!(
            source.receive_result(new),
            Err(SourceError::Cage(cage::Error::Cancelled))
        );
        source.forget_receive(new).unwrap();
    }
    19
}

fn leave_open_receipts(current: &mut Current) -> u64 {
    let source = current.cage_source().unwrap().unwrap();
    let receives = core::array::from_fn(|_| source.reserve_receive().unwrap());
    let previous = OPEN_RECEIPTS
        .acquire(|stored| stored.replace(receives))
        .unwrap();
    for old in previous.into_iter().flatten() {
        assert!(!receives.contains(&old));
        assert_eq!(
            source.forget_receive(old),
            Err(SourceError::Cage(cage::Error::StaleReceive))
        );
    }
    current.yield_now().unwrap();
    let source = current.cage_source().unwrap().unwrap();
    assert!(matches!(source.receive_result(receives[0]), Ok(Some(_))));
    assert_eq!(source.receive_result(receives[1]), Ok(None));
    20
}

#[inline(never)]
fn check_open_receipt_retirement(
    execution: &'static Resident,
    nest_owner: &Custody<'_, '_>,
    base: u64,
    supply: &'static PendPool<NestReserve>,
) {
    let space = OPEN_RECEIPT_SPACE.create().unwrap();
    let cage = space.reference();
    let owner = space.receipts();
    let source = CageSource::from_owner(&space);
    let window = range(base, base + 4096);
    let issuer = &nest_owner.reserve_issuer();
    let (holding, revoker) = issuer
        .issue_reserve(
            RootSupply::new(supply, &OPEN_RECEIPT_ROOT),
            limen_server::basis::nest::logical_range(window),
            Fast,
        )
        .unwrap();
    let kept = space.reserve().unwrap();
    let kept_handle = share_reserve_to_cage(issuer, holding, &space, kept, Fast).unwrap();
    // Reuse a binding position while the shared Cage and its independent
    // owner-audience receipt stay open.
    for round in 0..5 {
        let unit = unsafe {
            limen_server::cross::founding::create_local(
                &execution.units,
                leave_open_receipts,
                nest_owner,
                Some(cage),
            )
        }
        .unwrap();
        admission::submit(&execution.units, &execution.room, unit).unwrap();
        let yielded = occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
        )
        .unwrap()
        .unwrap();
        assert_eq!(yielded.unit(), unit);
        occupancy_leave::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            yielded,
        )
        .unwrap();
        let [delivered, pending] = OPEN_RECEIPTS.acquire(|stored| stored.unwrap()).unwrap();
        let installed = share_reserve_to_cage(issuer, holding, &space, delivered, Fast).unwrap();
        let before_end = ReserveDelivery::prepare(holding, &space, pending).unwrap();
        let before_reuse = ReserveDelivery::prepare(holding, &space, pending).unwrap();
        assert_eq!(cage.advance_receive_retirement(), Ok(false));
        assert_eq!(owner.forget(delivered), Err(cage::Error::WrongAudience));
        let ended = occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
        )
        .unwrap()
        .unwrap();
        assert_eq!(ended.unit(), unit);
        occupancy_leave::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            ended,
        )
        .unwrap();
        ending::finish_end(&execution.units, &execution.room, unit).unwrap();
        assert_eq!(execution.units.reap(unit), Ok(End::Returned { value: 20 }));
        assert_eq!(cage.counts(), Ok((0, 0)));
        assert_eq!(
            before_end.transfer(issuer, Fast),
            Err(DeliveryError::Cage(cage::Error::StaleBinding))
        );
        if round == 0 {
            // A normal reservation can advance one obligation without a
            // dedicated worker and can immediately reuse the retired slot.
            let replacement = space.reserve().unwrap();
            assert_ne!(replacement, delivered);
            assert_eq!(owner.cancel(replacement), Ok(Cancel::Cancelled));
            owner.forget(replacement).unwrap();
        } else {
            assert_eq!(cage.advance_receive_retirement(), Ok(true));
        }
        assert_eq!(cage.advance_receive_retirement(), Ok(true));
        assert_eq!(cage.advance_receive_retirement(), Ok(false));
        assert_eq!(owner.result(kept), Ok(Some(kept_handle)));
        assert_eq!(owner.forget(delivered), Err(cage::Error::StaleReceive));
        assert_eq!(
            before_reuse.transfer(issuer, Fast),
            Err(DeliveryError::Cage(cage::Error::StaleReceive))
        );
        source.release(installed, Fast).unwrap();
    }

    let receiving = space.reserve().unwrap();
    let (child, _) = issuer
        .derive_reserve(
            holding,
            supply,
            &OPEN_RECEIPT_CHILD,
            limen_server::basis::nest::logical_range(window),
            Fast,
        )
        .unwrap();
    let prepared = ReserveDelivery::prepare(child, &space, receiving).unwrap();
    let sweep = revoker.revoke().unwrap();
    assert_eq!(
        prepared.share(issuer, Fast),
        Err(DeliveryError::Nest(mapping::Error::Pend(
            pend::Error::Revoked
        )))
    );
    assert_eq!(owner.result(receiving), Ok(None));
    assert_eq!(owner.cancel(receiving), Ok(Cancel::Cancelled));
    owner.forget(receiving).unwrap();
    child.release().unwrap();
    mapping_tests::reserve_authority::record(child.pend_id(), |cursor| {
        supply.discover_child(cursor, 64)
    })
    .reclaim(Fast)
    .unwrap();
    assert_eq!(sweep.pend_id(), holding.pend_id());

    assert_eq!(cage.counts(), Ok((0, 0)));
    assert_eq!(cage.advance_receive_retirement(), Ok(false));
    owner.forget(kept).unwrap();
    source.release(kept_handle, Fast).unwrap();
    holding.release().unwrap();
    mapping_tests::reserve_authority::root(nest_owner, supply, holding.pend_id())
        .reclaim(Fast)
        .unwrap();
    space.begin_close().unwrap();
    for _ in 0..8 {
        assert_eq!(space.advance_close(Fast), Ok(CloseProgress::Pending));
    }
    assert_eq!(space.advance_close(Fast), Ok(CloseProgress::Retired));
    metal::boot::treaty::write(
        "PASS cage-open-receipts bindings=5 owner=1 late=1 reuse=1 ancestor=1\n",
    );
}

#[inline(never)]
fn check_receipt_retirement(
    execution: &'static Resident,
    owner: &Custody<'_, '_>,
    base: u64,
    supply: &'static PendPool<NestReserve>,
) {
    let (receipts, kept, kept_handle, branch) = {
        let space = RECEIPT_SPACE.create().unwrap();
        let kept = space.reserve().unwrap();
        let observer = unsafe {
            limen_server::cross::founding::create_local(
                &execution.units,
                observe_receipts,
                owner,
                Some(space.reference()),
            )
        }
        .unwrap();
        admission::submit(&execution.units, &execution.room, observer).unwrap();
        let yielded = occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
        )
        .unwrap()
        .unwrap();
        assert_eq!(yielded.unit(), observer);
        occupancy_leave::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            yielded,
        )
        .unwrap();
        let [delivered, cancelled] = RECEIPT_WITNESS.acquire(|stored| stored.unwrap()).unwrap();
        let issuer = &owner.reserve_issuer();
        let (holding, revoker) = issuer
            .issue_reserve(
                RootSupply::new(supply, &RECEIPT_ROOT),
                limen_server::basis::nest::logical_range(range(base, base + 4096)),
                Fast,
            )
            .unwrap();
        let kept_handle = share_reserve_to_cage(issuer, holding, &space, kept, Fast).unwrap();
        share_reserve_to_cage(issuer, holding, &space, delivered, Fast).unwrap();
        holding.release().unwrap();
        assert_eq!(
            space.receipts().result(delivered),
            Err(cage::Error::WrongAudience)
        );
        assert_eq!(
            space.receipts().forget(cancelled),
            Err(cage::Error::WrongAudience)
        );
        space.begin_close().unwrap();
        for _ in 0..9 {
            assert_eq!(space.advance_close(Fast), Ok(CloseProgress::Pending));
        }
        assert_eq!(space.reference().counts(), Ok((1, 0)));
        let ended = occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
        )
        .unwrap()
        .unwrap();
        assert_eq!(ended.unit(), observer);
        occupancy_leave::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            ended,
        )
        .unwrap();
        ending::finish_end(&execution.units, &execution.room, observer).unwrap();
        assert_eq!(
            execution.units.reap(observer),
            Ok(End::Returned { value: 18 })
        );
        (space.receipts(), kept, kept_handle, revoker.pend_id())
    };

    // Recover from the resident space. The worker has no Unit-owned token.
    let successor = RECEIPT_SPACE.resume_close().unwrap().unwrap();
    for _ in 0..7 {
        assert_eq!(successor.advance_close(Fast), Ok(CloseProgress::Pending));
    }
    assert_eq!(receipts.result(kept), Ok(Some(kept_handle)));
    receipts.forget(kept).unwrap();
    assert_eq!(successor.advance_close(Fast), Ok(CloseProgress::Retired));
    mapping_tests::reserve_authority::root(owner, supply, branch)
        .reclaim(Fast)
        .unwrap();

    let next = RECEIPT_SPACE.create().unwrap();
    assert_eq!(next.receipts().result(kept), Err(cage::Error::StaleReceive));
    let unit = unsafe {
        limen_server::cross::founding::create_local(
            &execution.units,
            reject_old_receipts,
            owner,
            Some(next.reference()),
        )
    }
    .unwrap();
    admission::submit(&execution.units, &execution.room, unit).unwrap();
    let ended = occupancy_entry::enter(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
    )
    .unwrap()
    .unwrap();
    assert_eq!(ended.unit(), unit);
    occupancy_leave::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        ended,
    )
    .unwrap();
    ending::finish_end(&execution.units, &execution.room, unit).unwrap();
    assert_eq!(execution.units.reap(unit), Ok(End::Returned { value: 19 }));
    next.begin_close().unwrap();
    for _ in 0..8 {
        assert_eq!(next.advance_close(Fast), Ok(CloseProgress::Pending));
    }
    assert_eq!(next.advance_close(Fast), Ok(CloseProgress::Retired));
    metal::boot::treaty::write(
        "PASS pendspace-history observer-ended=1 abandoned=2 retained=1 stale=1\n",
    );
}

fn execution() -> &'static Resident {
    unsafe { (&*(&raw const EXECUTION)).assume_init_ref() }
}

fn nest() -> &'static NestStorage {
    unsafe { (&*(&raw const NEST)).assume_init_ref() }
}

fn range(start: u64, end: u64) -> InternalRange {
    InternalRange::new(InternalAddress::new(start), InternalAddress::new(end)).unwrap()
}

fn check_refs(id: NestId, phase: Phase, references: usize) {
    let observation = nest().locate(id).observe().unwrap();
    assert_eq!(observation.phase, phase);
    assert_eq!(observation.seats, references);
}

fn never(_: &mut Current) -> u64 {
    panic!("cancelled dormant Unit ran");
}

/// A single, restartable supervisor load through the installed test mapping.
#[unsafe(naked)]
unsafe extern "win64" fn load_witness(_alias: usize) -> u64 {
    core::arch::naked_asm!("mov rax, [rcx]", "ret")
}

fn continuation(current: &mut Current) -> u64 {
    let nest = execution().units.nest(current.id()).unwrap().unwrap();
    check_refs(nest, Phase::Closing, 1);
    let alias = ALIAS.load(Ordering::Relaxed);
    let pc = (load_witness as *const ()).addr();
    assert_eq!(
        unsafe { current.allow_page_fault_in(pc..pc + 1) },
        Err(limen_server::cross::fault::Error::Unsupported)
    );
    assert_eq!(unsafe { load_witness(alias) }, WITNESS.0[0]);
    let local = core::hint::black_box(42u64);
    let before = ptr::from_ref(&local).addr();
    current.yield_now().unwrap();
    assert_eq!(execution().units.nest(current.id()), Ok(Some(nest)));
    assert_eq!(ptr::from_ref(&local).addr(), before);
    check_refs(nest, Phase::Closing, 1);
    core::hint::black_box(local)
}

pub fn check(boot: Boot<'_>, complete: fn() -> !) -> ! {
    let installed = construct(&boot);
    uefi_fixture::check_major_guard();
    let prepared = check_memory(installed);
    uefi_fixture::check_major_guard();
    execute(boot, prepared, complete)
}

// Keep the rejected transfer and its returned owner in this short-lived frame.
#[inline(never)]
unsafe fn prepare_borrowed<'control, 'scope>(
    root: tree::Node,
    control: &'control mut LocalContext<'scope>,
    old: NonNull<u64>,
) -> Usage<'control, 'scope, CellPage> {
    let prepared =
        unsafe { Usage::prepare_shared(root.store, root.id, control, old, 0, Fast) }.unwrap();
    let (prepared, failure) = prepared.detach(Fast).err().unwrap();
    assert_eq!(failure, TableError::Scope);
    prepared
}

// Finish construction before entering any of the native memory scenarios.
// In particular, rejected construction and table-custody temporaries must
// not remain on the stack while the original mappings are exercised.
#[inline(never)]
fn construct(boot: &Boot<'_>) -> Installed {
    uefi_fixture::check_handoff(boot, None);
    let physical = WINDOW.inspect(boot);
    let mut evidence = Retirement::new(physical);
    unsafe {
        evidence.record(Condition::NoEarlyBorrow);
        evidence.record(Condition::TranslationRetired);
        evidence.record(Condition::DevicesIsolated);
    }

    let original = unsafe { Controls::current() };
    let (control, format) = unsafe { admit_root(boot.processor()) }.unwrap();
    let control = unsafe { (&mut *(&raw mut CONTROL)).write(control) };
    let old = NonNull::new(ptr::with_exposed_provenance_mut::<u64>(original.cr3)).unwrap();
    assert!(boot.image().end().get() <= 1 << 39 && physical.end().get() <= 1 << 39);
    assert_ne!(unsafe { old.as_ptr().read_volatile() } & 1, 0);
    let slot = (1..256)
        .find(|&index| unsafe { old.as_ptr().add(index).read_volatile() } == 0)
        .expect("unused original PML4 slot");
    let tree = unsafe {
        Tree::prepare(
            boot,
            physical,
            &evidence,
            metal_x86_64::mmu::format::internal(format),
            19,
        )
    };
    let [leaf, _, _, root] = tree.nodes;
    let witness = ptr::from_ref(&WITNESS).addr() as u64;
    assert!(boot.image().covers(memory::extent(witness, witness + 4096)));
    unsafe {
        map_leaf(
            leaf.store,
            leaf.id,
            0,
            PhysicalAddress::new(witness),
            LeafAccess::ReadOnly,
            Memory::Normal,
            Fast,
        )
    }
    .unwrap();
    tree.link([0, 0, slot]);
    let context = unsafe {
        (&mut *(&raw mut DECK_SUPPLY)).fund(
            tree.allowance,
            memory::extent(
                physical.end().get() - 12 * 4096,
                physical.end().get() - 10 * 4096,
            ),
            memory::mapped,
        )
    };
    ALIAS.store(slot << 39, Ordering::Relaxed);
    let prepared = unsafe { prepare_borrowed(root, control, old) };
    unsafe {
        static mut ASSOCIATIONS: limen_server::basis::mapping::LinkStorage<1> =
            limen_server::basis::mapping::LinkStorage::new();
        let first = (&mut *(&raw mut NEST)).write(
            NestStorage::new(
                &mut *(&raw mut SPANS),
                &mut *(&raw mut MEMOS),
                &mut *(&raw mut VIEWS),
                &mut *(&raw mut DECKS),
                &mut *(&raw mut ASSOCIATIONS),
            )
            .unwrap(),
        );
        static mut REQUESTS: limen_server::basis::mapping::RecoveryRequests<3> =
            limen_server::basis::mapping::RecoveryRequests::new();
        first
            .track_recovery_requests(&mut *(&raw mut REQUESTS))
            .unwrap();
        static mut RECOVERY_SOURCES: limen_server::basis::mapping::RecoveryStorage<1> =
            limen_server::basis::mapping::RecoveryStorage::new();
        first
            .track_recovery_sources(&mut *(&raw mut RECOVERY_SOURCES))
            .unwrap();
        first.track_members(&mut *(&raw mut MEMBERS)).unwrap();
    }
    static PAGER: HoldingSlot<DeckPermit> = HoldingSlot::new();
    static QUALIFICATION: mapping::Qualification = mapping::Qualification::new();
    static PROCESSOR_SOURCE: limen_server::cross::custody::internal::Source =
        limen_server::cross::custody::internal::Source::new(&QUALIFICATION);
    // A prepared root is not a real installed Nest.
    static mut EFFECTS: limen_server::cross::custody::internal::Effects<1> =
        limen_server::cross::custody::internal::Effects::new();
    let effects = unsafe { &mut *(&raw mut EFFECTS) };
    use limen_server::basis::{
        cage::{CageStorage, ObjectRoots},
        mapping::{NestClose, NestDestination},
    };
    static HOME: CageStorage = CageStorage::new();
    static mut ROOTS: ObjectRoots<16> = ObjectRoots::new();
    // The guest lends these permanent positions exclusively to this Nest.
    static NEST_CLOSE: NestClose = NestClose::with_roots(unsafe { &mut *(&raw mut ROOTS) });
    let home = HOME.create().unwrap();
    let destination = NestDestination::new(home.directory(), &NEST_CLOSE);
    let (mut prepared, effects, failure) = nest()
        .publish(
            destination,
            prepared,
            effects,
            &PROCESSOR_SOURCE,
            {
                static CLOSE: DeckClose = DeckClose::new();
                DeckPublication::new(RootSupply::new(context.pend, &PAGER), &CLOSE)
            },
            limen_server::utils::sync::treaty::TurnMode::Fast,
        )
        .err()
        .unwrap();
    assert_eq!(failure, mapping::Error::State);
    unsafe { prepared.install() }.unwrap();
    let (mut owner, pager, _, _object) = nest()
        .publish(
            destination,
            prepared,
            effects,
            &PROCESSOR_SOURCE,
            {
                static CLOSE: DeckClose = DeckClose::new();
                DeckPublication::new(RootSupply::new(context.pend, &PAGER), &CLOSE)
            },
            limen_server::utils::sync::treaty::TurnMode::Fast,
        )
        .ok()
        .unwrap();
    let id = owner.id();
    assert_eq!(
        owner.observe_deck(owner.deck()).unwrap().root,
        Some(root.id)
    );
    check_refs(id, Phase::Living, 0);
    let vacant = (1..256).find(|&index| index != slot).unwrap() as u64;
    let base = vacant << 39;
    assert_eq!(
        owner.reserve_span(limen_server::basis::nest::logical_range(range(
            0x1000, 0x2000
        ))),
        Err(mapping::Error::Scope)
    );
    let alias = (slot as u64) << 39;
    assert_eq!(
        owner.reserve_span(limen_server::basis::nest::logical_range(range(
            alias,
            alias + 4096
        ))),
        Err(mapping::Error::Scope)
    );
    assert_eq!(
        owner.reserve_span(limen_server::basis::nest::logical_range(range(
            base + 1,
            base + 4096
        ))),
        Err(mapping::Error::Scope)
    );
    let first = owner
        .reserve_span(limen_server::basis::nest::logical_range(range(
            base,
            base + 4096,
        )))
        .unwrap();
    assert_eq!(
        owner.reserve_span(limen_server::basis::nest::logical_range(range(
            base,
            base + 8192
        ))),
        Err(mapping::Error::Conflict)
    );
    let second = owner
        .reserve_span(limen_server::basis::nest::logical_range(range(
            base + 4096,
            base + 8192,
        )))
        .unwrap();
    assert_eq!(
        owner.reserve_span(limen_server::basis::nest::logical_range(range(
            base + 8192,
            base + 12288
        ))),
        Err(mapping::Error::Capacity)
    );
    owner.nest().begin_release_span(first).unwrap();
    assert_eq!(
        owner.nest().observe_span(first).unwrap().phase,
        SpanPhase::Shutting
    );
    assert_eq!(
        owner.reserve_span(limen_server::basis::nest::logical_range(range(
            base,
            base + 4096
        ))),
        Err(mapping::Error::Conflict)
    );
    owner.finish_release_span(first).unwrap();
    let replacement = owner
        .reserve_span(limen_server::basis::nest::logical_range(range(
            base,
            base + 4096,
        )))
        .unwrap();
    assert_ne!(replacement, first);
    assert_eq!(owner.finish_release_span(first), Err(mapping::Error::Gone));
    owner.nest().begin_release_span(replacement).unwrap();
    owner.finish_release_span(replacement).unwrap();
    owner.nest().begin_release_span(second).unwrap();
    owner.finish_release_span(second).unwrap();
    Installed {
        owner,
        tree,
        original,
        format,
        pager,
        context,
        physical,
        base,
        alias,
    }
}

// The live installed owner and real table material move here only after
// construction returns. Keep the large setup and effect frames disjoint.
#[inline(never)]
fn check_memory(installed: Installed) -> Prepared {
    let Installed {
        mut owner,
        mut tree,
        original,
        format,
        pager,
        context,
        physical,
        base,
        alias,
    } = installed;
    // A new private subtree covers two adjacent leaf-table prefixes.
    // Supply all three actual table pages before accepting the range.
    let spare_start = physical.start().get() + 6 * 4096;
    let data_start = (spare_start + 3 * 4096).next_multiple_of(8192);
    let data = memory::extent(data_start, data_start + 8192);
    let staging = memory::extent(physical.end().get() - 4096, physical.end().get());
    let issue_material =
        memory::extent(physical.end().get() - 4 * 4096, physical.end().get() - 4096);
    let flat_material = memory::extent(
        physical.end().get() - 8 * 4096,
        physical.end().get() - 6 * 4096,
    );
    let cell_material = memory::extent(
        physical.end().get() - 6 * 4096,
        physical.end().get() - 4 * 4096,
    );
    let reserve_material = memory::extent(
        physical.end().get() - 10 * 4096,
        physical.end().get() - 8 * 4096,
    );
    let push_material = memory::extent(
        physical.end().get() - 14 * 4096,
        physical.end().get() - 13 * 4096,
    );
    let pull_material = memory::extent(
        physical.end().get() - 13 * 4096,
        physical.end().get() - 12 * 4096,
    );
    assert!(!data.overlaps(push_material) && !data.overlaps(pull_material));
    assert!(!data.overlaps(reserve_material));
    assert!(!data.overlaps(cell_material) && !data.overlaps(flat_material));
    assert!(physical.covers(data) && !data.overlaps(staging) && !data.overlaps(issue_material));
    let [middle, left, right] = core::array::from_fn(|index| {
        let start = spare_start + index as u64 * 4096;
        unsafe {
            tree.prepare_node(
                metal_x86_64::mmu::format::internal(format),
                usize::from(index == 0),
                memory::extent(start, start + 4096),
            )
        }
    });
    let head = (middle.store, middle.id);
    let funding = unsafe { cell_supply::fund(tree.allowance, cell_material, memory::mapped) };
    let flat_funding = unsafe {
        (&mut *(&raw mut FLAT_SUPPLY)).fund(tree.allowance, flat_material, memory::mapped)
    };
    let reserve = unsafe {
        (&mut *(&raw mut RESERVE_SUPPLY)).fund(tree.allowance, reserve_material, memory::mapped)
    };
    let push = unsafe {
        (&mut *(&raw mut PUSH_SUPPLY)).fund(
            tree.allowance,
            push_material,
            memory::mapped,
            context.edges,
        )
    };
    let pull = unsafe {
        (&mut *(&raw mut PULL_SUPPLY)).fund(
            tree.allowance,
            pull_material,
            memory::mapped,
            context.edges,
        )
    };
    unsafe {
        mapping_tests::check(
            &mut owner,
            nest(),
            pager,
            None,
            tree.allowance,
            data,
            staging,
            issue_material,
            funding.pend,
            flat_funding.pend,
            reserve.pend,
            context.pend,
            (push.pend, pull.pend),
            alias + (1 << 30) + (1 << 21) - 4096,
            &[head],
            &[
                (head, 0, (left.store, left.id)),
                (head, 1, (right.store, right.id)),
            ],
            memory::mapped,
            |address| {
                let value: u64;
                asm!("mov {}, [{}]", out(reg) value, in(reg) address, options(nostack, readonly));
                value
            },
            |address, value| {
                asm!("mov [{}], {}", in(reg) address, in(reg) value, options(nostack));
            },
            |_, physical, observed| {
                let expected = format
                    .leaf(
                        physical,
                        0,
                        metal::memory::mmu::treaty::Privilege::Kernel,
                        LeafAccess::ReadOnly,
                        Memory::Normal,
                    )
                    .unwrap();
                assert!(format.matches_leaf(expected, observed));
            },
        )
    };
    mapping_tests::deck_authority::settle(nest(), owner.id(), context.pend);
    unsafe {
        pull.finish();
        push.finish();
        context.finish();
        flat_funding.finish();
        funding.finish();
    }
    uefi_fixture::check_major_guard();
    unsafe {
        mapping_tests::check_pruning(
            &mut owner,
            tree.allowance,
            alias + (1 << 30) + (1 << 21) - 4096,
            &[head],
            &[
                (head, 0, (left.store, left.id)),
                (head, 1, (right.store, right.id)),
            ],
        )
    };
    for node in tree.spares.iter().flatten() {
        assert_eq!(node.store.locate(node.allocation), Ok(None));
    }
    assert_eq!(tree.allowance.balance().unwrap().occupied().get(), 6 * 4096);
    // The original Nest retirement must close and settle this reservation
    // before it can withdraw its native root.
    let remaining = owner
        .reserve_span(limen_server::basis::nest::logical_range(range(
            base,
            base + 4096,
        )))
        .unwrap();
    uefi_fixture::check_major_guard();
    Prepared {
        owner,
        tree,
        original,
        span: remaining,
        reserve,
    }
}

#[inline(never)]
fn execute(mut boot: Boot<'_>, prepared: Prepared, complete: fn() -> !) -> ! {
    let Prepared {
        owner,
        tree,
        original,
        span: remaining,
        reserve,
    } = prepared;
    let id = owner.id();
    let base = owner
        .nest()
        .observe_span(remaining)
        .unwrap()
        .range
        .start()
        .get();
    let dispatchers = unsafe { &mut *(&raw mut DISPATCHERS) };
    assert!(
        dispatchers
            .supply(0, unsafe { &mut *(&raw mut DISPATCH_STACK) })
            .is_ok()
    );
    let execution = Resident::new(
        boot.take_major().unwrap(),
        boot.terminal(),
        KernelProfile::Deck,
        unsafe { &mut *(&raw mut STACKS) },
        unsafe { &mut *(&raw mut RECORDS) },
        unsafe { &mut *(&raw mut ADMISSIONS) },
        unsafe { &mut *(&raw mut PARTICIPANTS) },
        dispatchers,
    )
    .map_err(|failure| failure.reason)
    .unwrap();
    let space = PROBE_SPACE.create().unwrap();
    let peer = PEER_SPACE.create().unwrap();
    let peer_receive = peer.reserve().unwrap();
    let issuer = owner.reserve_issuer();
    let (holding, revoker) = issuer
        .issue_reserve(
            RootSupply::new(reserve.pend, &PROBE_ROOT),
            limen_server::basis::nest::logical_range(range(base, base + 4096)),
            Fast,
        )
        .unwrap();
    let receipts = core::array::from_fn(|_| space.reserve().unwrap());
    let handles = receipts
        .map(|receive| share_reserve_to_cage(&issuer, holding, &space, receive, Fast).unwrap());
    let pending = space.reserve().unwrap();
    let probe = unsafe {
        limen_server::cross::founding::create_local(
            &execution.units,
            use_closing_space,
            &owner,
            Some(space.reference()),
        )
    }
    .unwrap();
    let unit = unsafe {
        limen_server::cross::founding::create_local(
            &execution.units,
            continuation,
            &owner,
            Some(space.reference()),
        )
    }
    .unwrap();
    assert_eq!(
        unsafe {
            limen_server::cross::founding::create_local(&execution.units, never, &owner, None)
        },
        Err(FoundingError::Capacity)
    );
    space.begin_close().unwrap();
    assert_eq!(space.reserve(), Err(cage::Error::Shutting));
    assert_eq!(
        unsafe {
            limen_server::cross::founding::create_local(
                &execution.units,
                never,
                &owner,
                Some(space.reference()),
            )
        },
        Err(FoundingError::Cage(cage::Error::Shutting))
    );
    assert_eq!(
        share_reserve_to_cage(&issuer, holding, &space, pending, Fast),
        Err(DeliveryError::Cage(cage::Error::Shutting))
    );
    holding.release().unwrap();
    assert_eq!(space.receipts().result(pending), Ok(None));
    for _ in 0..9 {
        assert_eq!(space.advance_close(Fast), Ok(CloseProgress::Pending));
    }
    assert_eq!(
        space.receipts().result(pending),
        Err(cage::Error::Cancelled)
    );
    static mut OWNER: MaybeUninit<RefCell<Custody<'static, 'static>>> = MaybeUninit::uninit();
    let owner = unsafe { (&mut *(&raw mut OWNER)).write(RefCell::new(owner)) };
    unsafe {
        (&mut *(&raw mut PROBE)).write(CloseProbe {
            owner,
            space,
            peer,
            receipts,
            pending,
            handles,
            peer_receive,
            branch: revoker.pend_id(),
        })
    };
    admission::submit(&execution.units, &execution.room, probe).unwrap();
    let execution = unsafe { (&mut *(&raw mut EXECUTION)).write(execution) };
    let initial = Initial {
        processor: ProcessorId::new(boot.processor()),
        owner,
        tree: RefCell::new(Some(tree)),
        reserve: RefCell::new(Some(reserve)),
        original,
        id,
        span: remaining,
        unit,
        probe,
        complete,
    };
    let entry = unsafe { (&mut *(&raw mut RUNTIME)).write(RuntimeEntry::new(schedule, initial)) };
    uefi_fixture::check_major_guard();
    unsafe { execution.dispatchers.run(entry) }.expect("resident dispatcher")
}

/// A reservation retains the original native Context without publishing the
/// candidate Unit into the member directory used by projection and recovery.
fn staged_member(owner: &Custody<'_, '_>, processor: ProcessorId, live: UnitId) -> UnitId {
    use limen_server::cross::founding::{
        self as creation, CreateInput, CreateSlot, Creation, KernelStart,
    };

    static REQUEST: CreateSlot = CreateSlot::new();
    static ENTRY: KernelStart = KernelStart::new(never);
    let members = || {
        core::array::from_fn::<_, 3, _>(|slot| {
            owner.nest().deck_member_at(owner.deck(), slot).unwrap()
        })
    };
    let original = members();
    assert_eq!(original.iter().flatten().count(), 1);
    assert!(original.contains(&Some(live)));
    check_refs(owner.id(), Phase::Living, 1);
    let input = CreateInput {
        units: &execution().units,
        entry: &ENTRY,
        processor,
        origin: Default::default(),
        cage: None,
        memory: Some(owner.execution_binding()),
        supervisor_permit: None,
        issues: None,
    };

    let reserve = || {
        let key = REQUEST.key().unwrap();
        let Creation::Prepared(token) = (unsafe { creation::prepare_unit(key, input) }).unwrap()
        else {
            panic!("expected original private Context reservation");
        };
        assert_eq!(members(), original);
        check_refs(owner.id(), Phase::Living, 2);
        (key, token)
    };
    let (key, cancelled) = reserve();
    creation::cancel_unit(cancelled)
        .map_err(|(error, _)| error)
        .unwrap();
    assert_eq!(members(), original);
    check_refs(owner.id(), Phase::Living, 1);
    key.acknowledge().unwrap();

    let (key, prepared) = reserve();
    let published = creation::publish_unit(prepared)
        .map_err(|(error, _)| error)
        .unwrap();
    let observed = members();
    assert_eq!(observed.iter().flatten().count(), 2);
    assert!(observed.contains(&Some(live)) && observed.contains(&Some(published.unit)));
    assert_eq!(
        execution().units.deck(published.unit),
        Ok(Some(owner.deck()))
    );
    check_refs(owner.id(), Phase::Living, 2);
    key.acknowledge().unwrap();
    published.unit
}

fn schedule(initial: &'static Initial) -> ! {
    let range = execution().dispatchers.resident_stack_range().unwrap();
    let watermark = unsafe { crate::stack::Watermark::paint(range) };
    finish_probe(initial);
    check_original_probe(
        &initial.owner.borrow(),
        initial.reserve_supply(),
        "probe completion",
    );
    exercise_receipts(initial);
    exercise_members(initial);
    unsafe { initial.reserve.borrow_mut().take().unwrap().finish() };
    drain_nest(initial);
    watermark.report("nest-lifecycle-dispatcher");
    (initial.complete)()
}

fn finish_probe(initial: &Initial) {
    let execution = execution();
    participation::attach(&execution.room, &execution.dispatchers).unwrap();
    let fixture = close_probe();
    let left = occupancy_entry::enter(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
    )
    .unwrap()
    .unwrap();
    assert_eq!(left.unit(), initial.probe);
    occupancy_leave::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        left,
    )
    .unwrap();
    ending::finish_end(&execution.units, &execution.room, initial.probe).unwrap();
    assert_eq!(
        execution.units.reap(initial.probe),
        Ok(End::Returned { value: 17 })
    );
    assert_eq!(fixture.space.reference().counts(), Ok((1, 0)));
    assert_eq!(
        fixture.space.advance_close(Fast),
        Ok(CloseProgress::Pending)
    );
    assert_eq!(
        fixture.space.receipts().result(fixture.pending),
        Err(cage::Error::Cancelled)
    );
}

#[inline(never)]
fn check_original_probe(
    owner: &Custody<'_, '_>,
    supply: &'static PendPool<NestReserve>,
    stage: &str,
) {
    let original = close_probe().branch;
    assert_eq!(
        mapping_tests::reserve_authority::root(owner, supply, original).reclaim(Fast),
        Err(pend::Error::Installed),
        "original Pend after {stage}: {original:?}"
    );
}

// Keep the receipt checks out of the member/close frame. The native
// dispatcher is bounded; these phases do not need that frame's temporaries.
#[inline(never)]
fn exercise_receipts(initial: &Initial) {
    let execution = execution();
    let owner = initial.owner.borrow();
    let base = owner
        .nest()
        .observe_span(initial.span)
        .unwrap()
        .range
        .start()
        .get();
    let supply = initial.reserve_supply();
    check_receipt_retirement(execution, &owner, base, supply);
    check_original_probe(&owner, supply, "receipt retirement");
    check_open_receipt_retirement(execution, &owner, base, supply);
    check_original_probe(&owner, supply, "open receipt retirement");
}

#[inline(never)]
fn exercise_members(initial: &Initial) {
    let execution = execution();
    let fixture = close_probe();
    let mut owner = initial.owner.borrow_mut();
    let id = initial.id;
    let base = owner
        .nest()
        .observe_span(initial.span)
        .unwrap()
        .range
        .start()
        .get();
    let unit = initial.unit;
    let dormant = staged_member(&owner, initial.processor, unit);
    let reserve_supply = initial.reserve_supply();
    check_original_probe(&owner, reserve_supply, "staged membership");
    let members =
        core::array::from_fn::<_, 3, _>(|i| owner.nest().deck_member_at(owner.deck(), i).unwrap());
    assert!(members.contains(&Some(unit)) && members.contains(&Some(dormant)));
    assert!(members.contains(&None));
    assert_eq!(
        owner.nest().deck_member_at(owner.deck(), 3),
        Err(mapping::Error::Scope)
    );
    assert_eq!(execution.units.nest(dormant), Ok(Some(id)));
    assert_eq!(execution.units.nest(unit), Ok(Some(id)));
    assert_eq!(execution.units.deck(dormant), Ok(Some(owner.deck())));
    assert_eq!(execution.units.deck(unit), Ok(Some(owner.deck())));
    check_refs(id, Phase::Living, 2);
    assert_eq!(
        unsafe {
            limen_server::cross::founding::create_local(&execution.units, never, &owner, None)
        },
        Err(FoundingError::Capacity)
    );
    assert_eq!(
        unsafe { limen_server::cross::founding::create(&execution.units, never) },
        Err(FoundingError::Unsupported)
    );
    // Failed Unit publication must return its exact prepaid membership slot.
    assert_eq!(
        core::array::from_fn::<_, 3, _>(|i| owner.nest().deck_member_at(owner.deck(), i).unwrap()),
        members
    );
    // This local root cannot provide a migratable execution profile.
    assert_eq!(
        unsafe { limen_server::cross::founding::create_migratable(&execution.units, never) },
        Err(FoundingError::Unsupported)
    );
    check_refs(id, Phase::Living, 2);

    owner.begin_delete().unwrap();
    assert_eq!(
        owner.reserve_span(limen_server::basis::nest::logical_range(range(
            base + 4096,
            base + 8192
        ))),
        Err(mapping::Error::Shut)
    );
    check_refs(id, Phase::Closing, 2);
    assert_eq!(owner.begin_drain(), Err(mapping::Error::Busy));
    assert_eq!(
        unsafe { owner.advance_retirement() },
        Err(mapping::Error::Busy)
    );
    assert_eq!(
        unsafe {
            limen_server::cross::founding::create_local(&execution.units, never, &owner, None)
        },
        Err(FoundingError::Nest(mapping::Error::Shut))
    );
    ending::stop_dormant(&execution.units, &execution.room, dormant).unwrap();
    assert_eq!(execution.units.nest(dormant), Ok(Some(id)));
    check_refs(id, Phase::Closing, 2);
    ending::finish_end(&execution.units, &execution.room, dormant).unwrap();
    ending::finish_end(&execution.units, &execution.room, dormant).unwrap();
    assert_eq!(execution.units.nest(dormant), Ok(None));
    assert_eq!(execution.units.deck(dormant), Ok(None));
    assert_eq!(execution.units.reap(dormant), Ok(End::Cancelled));
    let remaining =
        core::array::from_fn::<_, 3, _>(|i| owner.nest().deck_member_at(owner.deck(), i).unwrap());
    assert!(remaining.contains(&Some(unit)) && !remaining.contains(&Some(dormant)));
    assert_eq!(remaining.iter().flatten().count(), 1);
    check_refs(id, Phase::Closing, 1);
    metal::boot::treaty::write(
        "PASS nest-members original-units=2 rollback=1 ended-removed=1 other-retained=1\n",
    );
    // Existing Dormant references can still Submit after closure.
    admission::submit(&execution.units, &execution.room, unit).unwrap();
    let yielded = occupancy_entry::enter(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
    )
    .unwrap()
    .unwrap();
    assert_eq!(yielded.unit(), initial.unit);
    assert_eq!(
        execution.units.lifecycle(initial.unit),
        Ok(Lifecycle::Living)
    );
    assert_eq!(owner.begin_drain(), Err(mapping::Error::Busy));
    let withdraw =
        || admission::withdraw_ready(&execution.units, &execution.room, unit, yielded.admission());
    assert_eq!(withdraw(), Err(AdmissionError::Busy));
    assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(yielded)));
    assert_eq!(execution.dispatchers.pending_page_fault(yielded), Ok(None));
    occupancy_leave::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        yielded,
    )
    .unwrap();
    withdraw().unwrap();
    check_refs(initial.id, Phase::Closing, 1);
    assert_eq!(execution.units.deck(unit), Ok(Some(owner.deck())));
    assert!(execution.units.cage(unit).unwrap() == Some(fixture.space.reference()));
    assert_eq!(fixture.space.reference().counts(), Ok((1, 0)));
    assert_eq!(
        ending::stop_dormant(&execution.units, &execution.room, unit),
        Err(EndingError::Busy)
    );
    let readmitted = admission::submit(&execution.units, &execution.room, unit).unwrap();
    assert_ne!(readmitted, yielded.admission());
    assert_eq!(withdraw(), Err(AdmissionError::Gone));
    let ended = occupancy_entry::enter(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
    )
    .unwrap()
    .unwrap();
    assert_eq!(ended.unit(), initial.unit);
    assert_eq!(ended.admission(), readmitted);
    assert_eq!(
        execution.units.lifecycle(initial.unit),
        Ok(Lifecycle::Ending)
    );
    assert_eq!(
        ending::finish_end(&execution.units, &execution.room, initial.unit),
        Err(EndingError::Busy)
    );
    assert_eq!(owner.begin_drain(), Err(mapping::Error::Busy));
    check_refs(initial.id, Phase::Closing, 1);
    occupancy_leave::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        ended,
    )
    .unwrap();
    check_refs(initial.id, Phase::Closing, 1);
    assert_eq!(owner.begin_drain(), Err(mapping::Error::Busy));
    ending::finish_end(&execution.units, &execution.room, initial.unit).unwrap();
    ending::finish_end(&execution.units, &execution.room, initial.unit).unwrap();
    assert_eq!(execution.units.nest(initial.unit), Ok(None));
    assert_eq!(
        execution.units.reap(initial.unit),
        Ok(End::Returned { value: 42 })
    );
    check_refs(initial.id, Phase::Closing, 0);

    assert_eq!(fixture.space.reference().counts(), Ok((0, 0)));
    for step in 0..4 {
        // The first two positions were released by the original bound
        // Unit. Position two still owns the final original holding until
        // its closing step. Distinguish a lost record from a bad release.
        if step <= 2 {
            assert_eq!(
                mapping_tests::reserve_authority::root(&owner, reserve_supply, fixture.branch)
                    .reclaim(Fast),
                Err(pend::Error::Installed),
                "original Pend before closing step {step}"
            );
        }
        assert_eq!(
            fixture.space.advance_close(Fast),
            Ok(CloseProgress::Pending),
            "closing step {step}"
        );
    }
    assert_eq!(
        fixture.space.receipts().result(fixture.pending),
        Err(cage::Error::Cancelled)
    );
    assert_eq!(
        fixture.space.receipts().result(fixture.receipts[2]),
        Ok(Some(fixture.handles[2]))
    );
    assert_eq!(
        CageSource::from_owner(&fixture.space).release(fixture.handles[2], Fast),
        Err(SourceError::Cage(cage::Error::StaleHandle))
    );
    assert_eq!(
        fixture.space.advance_close(Fast),
        Ok(CloseProgress::Pending)
    );
    for receive in fixture.receipts.into_iter().chain([fixture.pending]) {
        fixture.space.receipts().forget(receive).unwrap();
    }
    assert_eq!(
        fixture.space.advance_close(Fast),
        Ok(CloseProgress::Retired)
    );
    let peer = fixture.peer.receipts();
    assert_eq!(peer.result(fixture.peer_receive), Ok(None));
    peer.cancel(fixture.peer_receive).unwrap();
    peer.forget(fixture.peer_receive).unwrap();
    mapping_tests::reserve_authority::root(&owner, reserve_supply, fixture.branch)
        .reclaim(Fast)
        .unwrap();
    metal::boot::treaty::write(
        "PASS pendspace-shutting bound-source=1 transfer-refused=1 release=1 last-binding=1 receipts=1\n",
    );
}

fn drain_nest(initial: &Initial) {
    let execution = execution();
    let mut owner = initial.owner.borrow_mut();
    owner.begin_drain().unwrap();
    check_refs(initial.id, Phase::Draining, 0);
    assert_eq!(
        occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Ok(None)
    );
    let tree = initial.tree.borrow_mut().take().unwrap();
    let root = tree.nodes[3];
    let mut retired = None;
    assert_eq!(unsafe { owner.advance_retirement() }, Ok(Progress::Pending));
    assert_ne!(unsafe { Controls::current() }, initial.original);
    assert_eq!(
        owner.nest().observe_span(initial.span).unwrap().phase,
        SpanPhase::Shutting
    );
    assert_eq!(unsafe { owner.advance_retirement() }, Ok(Progress::Pending));
    assert_eq!(
        owner.nest().observe_span(initial.span),
        Err(mapping::Error::Gone)
    );
    assert_ne!(unsafe { Controls::current() }, initial.original);
    assert_eq!(unsafe { owner.advance_retirement() }, Ok(Progress::Pending));
    assert_eq!(unsafe { Controls::current() }, initial.original);
    // The native predecessor is back, but the entire old tree still
    // belongs to its Draining Nest and cannot be made private.
    check_refs(initial.id, Phase::Draining, 0);
    assert_eq!(unsafe { owner.advance_retirement() }, Ok(Progress::Pending));
    assert_eq!(
        read_private(root.store, root.id, 0, Fast),
        Err(TableError::State)
    );
    assert_eq!(
        unsafe { root.store.retire_private(root.id, &mut retired, Fast) },
        Err(TableError::State)
    );
    assert!(retired.is_none());
    let mut previous = tree.allowance.balance().unwrap().occupied().get();
    let mut refunded = 0;
    let mut complete = false;
    let retirement_order = tree.nodes;
    for _ in 0..48 {
        let progress = unsafe { owner.advance_retirement() }.unwrap();
        let occupied = tree.allowance.balance().unwrap().occupied().get();
        assert!(occupied <= previous);
        if occupied < previous {
            assert_eq!(previous - occupied, 4096);
            let node = retirement_order[refunded];
            assert_eq!(node.store.locate(node.allocation), Ok(Some(node.id)));
            assert_eq!(
                unsafe { node.store.retire_private(node.id, &mut retired, Fast) },
                Err(TableError::State)
            );
            assert!(retired.is_none());
            refunded += 1;
            // Even the final physical refund is not the final receipt
            // acknowledgement or the original table-position release.
            assert_eq!(progress, Progress::Pending);
        }
        previous = occupied;
        if progress == Progress::Retired {
            complete = true;
            break;
        }
        check_refs(initial.id, Phase::Draining, 0);
        assert_eq!(
            unsafe {
                limen_server::cross::founding::create_local(&execution.units, never, &owner, None)
            },
            Err(FoundingError::Nest(mapping::Error::Shut))
        );
    }
    assert!(complete);
    assert_eq!(refunded, retirement_order.len());
    assert_eq!(
        nest().locate(initial.id).observe(),
        Err(mapping::Error::Gone)
    );
    assert_eq!(unsafe { owner.advance_retirement() }, Ok(Progress::Retired));
    assert_eq!(owner.begin_delete(), Err(mapping::Error::Gone));
    assert_eq!(
        unsafe {
            limen_server::cross::founding::create_local(&execution.units, never, &owner, None)
        },
        Err(FoundingError::Nest(mapping::Error::Gone))
    );
    tree.settle();
    uefi_fixture::check_major_guard();
    metal::boot::treaty::write(
        "PASS local-nest installed=1 rollback=1 shut=1 dormant=1 yield=1 ending=1 leave=1 refs=0 withdrawn=1 refund=4 prune=3 retired=1 stale=1 span=1\n",
    );
}
