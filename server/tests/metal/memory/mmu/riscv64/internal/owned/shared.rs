//! One installed root, one ordinary Projection, two harts and an actual Unit.
use super::*;
use core::sync::atomic::{
    AtomicUsize,
    Ordering::{Acquire, Release},
};
use guest::execution::Resident;
use limen_server::cross::mapping::internal::Custody;
use limen_server::{
    basis::{
        cage::{CageOwner, ObjectProgress, ObjectSlot, Published},
        cell::{
            self, AccessPreparation, AccessStorage, CellId, CellObject, CellPermit, CellReturn,
            Rights,
        },
        flat::{
            FlatObjectSlot, FlatPermit, FlatRight, FlatSlot, HoldingOperation, HoldingRequest,
            HoldingResult, HoldingStorage, RetirementProgress,
        },
        unit::End,
    },
    cross::execution::{self as handoff, Current},
    metal::{
        memory::{allocator::treaty::AllocationId, mmu::internal::Peer as HartPeer},
        platform::description::treaty::devicetree::DeviceTree,
        processor::treaty::RiscvCpus,
    },
};
use limen_treaty::model::{ByteOffset, ByteRange, PageCount, PageOffset, PageSize};

#[path = "../../../../../../basis/ordinary_ram/allocation.rs"]
mod allocation;

static CELL_HOME: CageStorage = CageStorage::new();
static CELL_OBJECT: ObjectSlot<CellObject> = ObjectSlot::new();
static RETURN: CellReturn = CellReturn::new();
static PHYSICAL: DirectSlot<CellPermit> = DirectSlot::new();
static ALLOC: AllocationConstruction = AllocationConstruction::new();
static SPEND: InitialSpend = InitialSpend::for_cells();

#[inline(never)]
fn publish_cell(
    tree: &Tree<'_>,
    slot: &'static CellSlot,
    physical: PhysicalRange,
) -> (CageOwner, Published<CellObject>, CellId, AllocationId) {
    let (material, spending, closing) =
        unsafe { allocation::allocate(tree.allowance, physical, mapped, &SPEND, &ALLOC) };
    let allocation = material.id();
    let private = slot.create_private(spending, material, Fast).ok().unwrap();
    let cell = private.id();
    closing.revoke().unwrap();
    spending.release().unwrap();
    let home = CELL_HOME.create().unwrap();
    let object = private
        .publish_in(home.directory(), &CELL_OBJECT, &RETURN, Fast)
        .ok()
        .unwrap();
    (home, object, cell, allocation)
}

// Close actual Cell disposition while its original Projection remains
// accepted. Revoking the physical Pend instead would test a different gate.
#[inline(never)]
fn close_cell(object: &Published<CellObject>, cell: CellId) {
    static HOME: CageStorage = CageStorage::new();
    static OBJECT: FlatObjectSlot = FlatObjectSlot::new();
    static HOLD: DirectSlot<FlatPermit> = DirectSlot::new();
    static RELEASE: DirectSlot<FlatPermit> = DirectSlot::new();
    static REQUEST: HoldingRequest = HoldingRequest::new();
    static mut HOLDINGS: HoldingStorage<1> = HoldingStorage::new();
    static mut SLOT: MaybeUninit<FlatSlot> = MaybeUninit::uninit();
    let slot =
        unsafe { (&mut *(&raw mut SLOT)).write(FlatSlot::new(&mut *(&raw mut HOLDINGS)).unwrap()) };
    let home = HOME.create().unwrap();
    let at = PageOffset::new(0);
    let pages = PageCount::new(2);
    let window = at.range(pages).unwrap();
    let (flat, issuer, _) = slot
        .publish_in(
            home.directory(),
            &OBJECT,
            pages,
            PageSize::new(PAGE).unwrap(),
            Fast,
        )
        .unwrap();
    let (hold, _) = issuer
        .issue(&flat, &HOLD, window, FlatRight::Hold, Fast)
        .unwrap();
    let (release, _) = issuer
        .issue(&flat, &RELEASE, window, FlatRight::Release, Fast)
        .unwrap();
    let ticket = REQUEST
        .prepare(
            HoldingOperation::HoldShared {
                target: flat.id(),
                at,
                hold: hold.reference(),
                publication: object.publication_id(),
                cell,
            },
            Fast,
        )
        .unwrap();
    let held = flat
        .hold_shared(at, object, cell, hold, ticket, Fast)
        .unwrap();
    let receipt = ticket.receipt().unwrap().unwrap();
    assert_eq!(receipt.result, HoldingResult::Held(held));
    ticket.acknowledge(receipt).unwrap();
    let ticket = REQUEST
        .prepare(
            HoldingOperation::Release {
                source: held,
                release: release.reference(),
                receiver: &RETURN,
            },
            Fast,
        )
        .unwrap();
    flat.release(held, &RETURN, release, ticket, Fast).unwrap();
    let receipt = ticket.receipt().unwrap().unwrap();
    assert_eq!(receipt.result, HoldingResult::Released { held, cell });
    ticket.acknowledge(receipt).unwrap();
    assert_eq!(RETURN.reservation(), Ok(None));
    assert_eq!(RETURN.observe(), Ok(Some(cell)));
    hold.release().unwrap();
    release.release().unwrap();
    HOLD.reclaim(hold.pend_id(), Fast).unwrap();
    RELEASE.reclaim(release.pend_id(), Fast).unwrap();
    home.begin_close().unwrap();
    assert!((0..32).any(|_| home.advance_close(Fast).unwrap() == CloseProgress::Retired));
    let returned = OBJECT.returned().unwrap().unwrap();
    let (original, delete) = returned.take().unwrap().into_parts();
    assert_eq!(original.id(), flat.id());
    returned.retire(Fast).unwrap();
    original.begin_delete(delete, Fast).unwrap();
    assert_eq!(
        flat.advance_retirement(delete, Fast),
        Ok(RetirementProgress::Retired)
    );
    delete
        .acknowledge(delete.receipt().unwrap().unwrap(), Fast)
        .unwrap();
}

#[inline(never)]
fn refund_cell(
    home: CageOwner,
    object: Published<CellObject>,
    authority: pend::HoldingAccess<CellPermit>,
    cell: CellId,
    allocation: AllocationId,
    physical: PhysicalRange,
) {
    authority.release().unwrap();
    PHYSICAL.reclaim(authority.pend_id(), Fast).unwrap();
    object.revoke(Fast).unwrap();
    assert!((0..16).any(|_| object.advance(Fast).unwrap() == ObjectProgress::Detached));
    let returned = CELL_OBJECT.returned().unwrap().unwrap();
    let custody = returned.take().unwrap();
    assert_eq!(custody.id(), cell);
    assert!(core::ptr::eq(custody.placed_return().unwrap(), &RETURN));
    returned.retire(Fast).unwrap();
    let mut material = None;
    unsafe { RETURN.retire(cell, &mut material, Fast) }.unwrap();
    let mut receipt = None;
    unsafe { material.unwrap().begin_return(&mut receipt) }
        .ok()
        .unwrap();
    let receipt = receipt.unwrap();
    let returned = receipt.finish(Fast).unwrap();
    assert_eq!(returned.allocation, allocation);
    assert_eq!(returned.physical, physical);
    receipt.acknowledge().unwrap();
    home.begin_close().unwrap();
    assert!((0..16).any(|_| home.advance_close(Fast).unwrap() == CloseProgress::Retired));
}

pub(super) const VA: u64 = ALIAS + PAGE;
pub(super) const WORD: u64 = 0xbb42;
#[repr(usize)]
#[derive(Clone, Copy)]
enum Step {
    PeerYielded = 1,
    CheckBreak,
    BreakFenced,
    CheckMake,
    MakeFenced,
    ResumeUnit,
    UnitEnded,
    CheckUnmap,
    UnmapFenced,
    Leave,
}

static STEP: AtomicUsize = AtomicUsize::new(0);
fn wait(step: Step) {
    smp::await_condition(
        || STEP.load(Acquire) == step as usize,
        "shared-root rendezvous",
    );
}
fn signal(step: Step) {
    STEP.store(step as usize, Release);
}

type Grant = pend::HoldingAccess<nest::ContextPermit>;
pub(super) struct Peer {
    pub(super) binding: limen_server::cross::mapping::internal::Binding,
    pub(super) original: &'static HartPeer,
    firmware: core::ops::Range<usize>,
    pub(super) permit: Grant,
    satp: Context,
}

pub(super) fn read_only() {
    assert_eq!(unsafe { (VA as *const u64).read_volatile() }, WORD);
    unsafe { mapping::image::expect_store_fault(VA) };
    assert_eq!(unsafe { (VA as *const u64).read_volatile() }, WORD);
}

fn run_unit(current: &mut Current) -> u64 {
    assert_eq!(current.processor(), smp::peer());
    assert_eq!(unsafe { (VA as *const u64).read_volatile() }, WORD - 1);
    unsafe { (VA as *mut u64).write_volatile(WORD) };
    current.yield_now().unwrap();
    assert_eq!(current.processor(), smp::peer());
    read_only();
    WORD
}

pub(super) fn on_peer(input: Peer, execution: &'static Resident) {
    let bytes = unsafe {
        core::slice::from_raw_parts(input.firmware.start as *const u8, input.firmware.len())
    };
    let tree = DeviceTree::new(bytes).unwrap();
    let cpus = RiscvCpus::read(&tree).unwrap().unwrap();
    let cpu = cpus.cpu(smp::peer() as u64).unwrap();
    let mut control = unsafe { admit_context(RiscvMmu::describe(&cpu).unwrap().unwrap()) }.unwrap();
    assert_eq!(Context::current(), Some(Context::BARE));
    let mut installation = unsafe { input.original.bind(&mut control) }.unwrap();
    unsafe { installation.install() }.unwrap();
    assert_eq!(Context::current(), Some(input.satp));
    let unit = unsafe {
        handoff::create_with_context_permit(
            &execution.units,
            run_unit,
            input.binding,
            input.permit,
            None,
        )
    }
    .unwrap();
    handoff::submit(&execution.units, &execution.room, unit).unwrap();
    let dispatch = |phase| {
        let occupied = handoff::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
        )
        .unwrap()
        .unwrap();
        assert_eq!(occupied.unit(), unit);
        assert_eq!(execution.units.lifecycle(unit), Ok(phase));
        handoff::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            occupied,
        )
        .unwrap();
    };
    dispatch(limen_server::basis::unit::Lifecycle::Live);
    signal(Step::PeerYielded);

    wait(Step::CheckBreak);
    assert!(matches!(
        handoff::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Err(handoff::Error::Nest(nest::Error::Busy))
    ));
    assert!(installation.synchronize().unwrap());
    signal(Step::BreakFenced);
    wait(Step::CheckMake);
    assert!(installation.synchronize().unwrap());
    signal(Step::MakeFenced);
    wait(Step::ResumeUnit);
    read_only();
    dispatch(limen_server::basis::unit::Lifecycle::Ending);
    handoff::finish_end(&execution.units, &execution.room, unit).unwrap();
    assert_eq!(
        execution.units.reap(unit),
        Ok(End::Returned { value: WORD })
    );
    shared_stop::dispatch(execution, &input);
    signal(Step::UnitEnded);
    wait(Step::CheckUnmap);
    assert!(installation.synchronize().unwrap());
    signal(Step::UnmapFenced);
    wait(Step::Leave);
    assert!(input.original.closing());
    unsafe { installation.withdraw() }.unwrap();
    assert_eq!(Context::current(), Some(Context::BARE));
}

#[inline(never)]
pub(super) fn check(owner: &mut Custody<'_, '_>, tree: &Tree<'_>, boot: &Boot<'_>, permit: Grant) {
    use nest::{
        Placement,
        ProjectionProgress::{Active, Pending, Removed},
    };
    static ACCESS: AccessPreparation = AccessPreparation::new();
    static SECOND: AccessPreparation = AccessPreparation::new();
    static mut ACCESSES: AccessStorage<2> = AccessStorage::new();
    static mut SLOT: MaybeUninit<CellSlot> = MaybeUninit::uninit();
    static mut PEER: MaybeUninit<HartPeer> = MaybeUninit::uninit();
    static PROTECT: nest::ProtectCompletion = nest::ProtectCompletion::new();
    static RETIRE: nest::MappingRetirement = nest::MappingRetirement::new();
    static RESERVE: DirectSlot<nest::NestReserve> = DirectSlot::new();
    static mut STALE_OFFER: MaybeUninit<HartPeer> = MaybeUninit::uninit();
    static mut REVOKED_OFFER: MaybeUninit<HartPeer> = MaybeUninit::uninit();
    static mut CLOSED_CELL_OFFER: MaybeUninit<HartPeer> = MaybeUninit::uninit();
    static mut AFTER_REJECTION: MaybeUninit<HartPeer> = MaybeUninit::uninit();
    let start = BASE + (PAGES as u64 - 2) * PAGE;
    let balance = tree.allowance.balance().unwrap();
    let slot = unsafe {
        (&mut *(&raw mut SLOT)).write(CellSlot::for_ordinary(&mut *(&raw mut ACCESSES)).unwrap())
    };
    let physical = extent(start, start + 2 * PAGE);
    let (home, object, cell, allocation) = publish_cell(tree, slot, physical);
    let request = cell::AccessRequest::for_admitted(
        owner.context(),
        owner.qualification().id(),
        Rights::READ_WRITE,
    );
    let full = ByteRange::new(ByteOffset::new(0), ByteOffset::new(2 * PAGE)).unwrap();
    let (authority, _) = object.issue_access(&PHYSICAL, full, request, Fast).unwrap();
    let bytes = ByteRange::new(ByteOffset::new(0), ByteOffset::new(PAGE)).unwrap();
    let addr = InternalAddress::new(VA);
    let map = |owner: &mut Custody<'_, '_>, placement| {
        let access = ACCESS.prepare(authority, bytes, request, Fast).unwrap();
        let view = unsafe { owner.map(placement, addr, &ACCESS, access, Fast) }.unwrap();
        assert_eq!(unsafe { owner.advance_projection(view, Fast) }, Ok(Active));
        view
    };
    let interval = addr.range(bytes.length()).unwrap().into();
    let (reserve, revoker) = owner
        .reserve_issuer()
        .issue_reserve(&RESERVE, interval, Fast)
        .unwrap();
    let span = owner
        .reserve_span_authorized(interval, reserve, Fast)
        .unwrap();
    let underfunded = owner
        .prepare_shared_offer::<SHARE_VIEWS, SHARE_MEMBERS>()
        .unwrap();
    assert!(matches!(
        unsafe {
            owner.share_installed_context::<SHARE_VIEWS, SHARE_MEMBERS, { SHARE_TURNS - 1 }>(
                underfunded,
                smp::peer(),
                &mut *(&raw mut STALE_OFFER),
            )
        },
        Err(nest::Error::Capacity)
    ));
    let discovered = owner
        .prepare_shared_offer::<SHARE_VIEWS, SHARE_MEMBERS>()
        .unwrap();
    let revoked = map(owner, Placement::Reserved(span));
    assert!(matches!(
        unsafe {
            owner.share_installed_context::<SHARE_VIEWS, SHARE_MEMBERS, SHARE_TURNS>(
                discovered,
                smp::peer(),
                &mut *(&raw mut STALE_OFFER),
            )
        },
        Err(nest::Error::Busy)
    ));
    revoker.revoke().unwrap();
    assert_eq!(
        owner.nest().observe_projection(revoked).unwrap().phase,
        nest::ProjectionPhase::Active
    );
    assert!(matches!(
        unsafe {
            owner.share_installed_context::<SHARE_VIEWS, SHARE_MEMBERS, SHARE_TURNS>(
                owner
                    .prepare_shared_offer::<SHARE_VIEWS, SHARE_MEMBERS>()
                    .unwrap(),
                smp::peer(),
                &mut *(&raw mut REVOKED_OFFER),
            )
        },
        Err(nest::Error::Shut)
    ));
    assert_eq!(
        unsafe { owner.advance_projection(revoked, Fast) },
        Ok(Removed)
    );
    owner.nest().begin_release_span(span).unwrap();
    owner.finish_release_span(span).unwrap();
    reserve.release().unwrap();

    let mapping = map(owner, Placement::Standalone);
    let view = mapping;
    owner
        .nest()
        .observe_retirement(mapping.mapping(), &RETIRE, Fast)
        .unwrap();
    unsafe { (VA as *mut u64).write_volatile(WORD - 1) };
    let original = unsafe {
        owner.share_installed_context::<SHARE_VIEWS, SHARE_MEMBERS, SHARE_TURNS>(
            owner
                .prepare_shared_offer::<SHARE_VIEWS, SHARE_MEMBERS>()
                .unwrap(),
            smp::peer(),
            &mut *(&raw mut PEER),
        )
    }
    .unwrap();
    static mut DUPLICATE: MaybeUninit<HartPeer> = MaybeUninit::uninit();
    assert!(matches!(
        unsafe {
            owner.share_installed_context::<SHARE_VIEWS, SHARE_MEMBERS, SHARE_TURNS>(
                owner
                    .prepare_shared_offer::<SHARE_VIEWS, SHARE_MEMBERS>()
                    .unwrap(),
                smp::peer(),
                &mut *(&raw mut DUPLICATE),
            )
        },
        Err(nest::Error::Switch(_))
    ));
    assert_eq!(
        unsafe { owner.begin_prune(addr, Fast) },
        Err(nest::Error::Table(TableError::State))
    );
    let charged = tree.allowance.balance().unwrap();
    let third = shared_third::start(owner, boot);
    smp::start_shared(Peer {
        binding: owner.execution_binding(),
        original,
        firmware: boot.device_tree().unwrap(),
        permit,
        satp: Context::current().unwrap(),
    });
    wait(Step::PeerYielded);
    assert_eq!(unsafe { (VA as *const u64).read_volatile() }, WORD);
    let second = SECOND
        .prepare(
            authority,
            ByteRange::new(ByteOffset::new(PAGE), ByteOffset::new(2 * PAGE)).unwrap(),
            request,
            Fast,
        )
        .unwrap();
    let second_addr = InternalAddress::new(VA + PAGE);
    let ticket = owner
        .begin_protect_observed(view, 1, Rights::READ, None, &PROTECT, Fast)
        .unwrap();
    for _ in 0..3 {
        assert_eq!(unsafe { owner.advance_projection(view, Fast) }, Ok(Pending));
        assert_eq!(
            owner.nest().observe_projection(view).unwrap().rights,
            Rights::READ_WRITE
        );
        assert_eq!(PROTECT.observe(ticket), Ok(None));
        assert_eq!(tree.allowance.balance(), Ok(charged));
    }
    assert_eq!(
        unsafe { owner.map(Placement::Standalone, second_addr, &SECOND, second, Fast) },
        Err(nest::Error::Busy)
    );
    assert_eq!(SECOND.observe(), Ok(Some(second)));
    signal(Step::CheckBreak);
    wait(Step::BreakFenced);
    assert_eq!(unsafe { owner.advance_projection(view, Fast) }, Ok(Pending));
    assert_eq!(PROTECT.observe(ticket), Ok(None));
    shared_third::advance(2);
    assert_eq!(unsafe { owner.advance_projection(view, Fast) }, Ok(Pending));
    assert_eq!(unsafe { owner.advance_projection(view, Fast) }, Ok(Pending));
    assert_eq!(PROTECT.observe(ticket), Ok(None));
    signal(Step::CheckMake);
    wait(Step::MakeFenced);
    assert_eq!(unsafe { owner.advance_projection(view, Fast) }, Ok(Pending));
    assert_eq!(PROTECT.observe(ticket), Ok(None));
    shared_third::advance(3);
    assert_eq!(unsafe { owner.advance_projection(view, Fast) }, Ok(Active));
    let result = PROTECT.observe(ticket).unwrap().unwrap();
    assert_eq!(result, nest::ProtectOutcome::Applied(ticket));
    PROTECT.acknowledge(result).unwrap();
    read_only();
    signal(Step::ResumeUnit);
    shared_stop::stop(boot, original);
    wait(Step::UnitEnded);
    owner.nest().begin_unmap(mapping.mapping()).unwrap();
    for _ in 0..2 {
        assert_eq!(unsafe { owner.advance_projection(view, Fast) }, Ok(Pending));
        assert_eq!(RETIRE.observe(mapping.mapping()), Ok(None));
        assert!(
            owner
                .nest()
                .mapping_at(owner.id(), addr.into())
                .unwrap()
                .is_some()
        );
        assert_eq!(tree.allowance.balance(), Ok(charged));
    }
    signal(Step::CheckUnmap);
    wait(Step::UnmapFenced);
    assert_eq!(unsafe { owner.advance_projection(view, Fast) }, Ok(Pending));
    assert_eq!(RETIRE.observe(mapping.mapping()), Ok(None));
    shared_third::advance(4);
    assert_eq!(unsafe { owner.advance_projection(view, Fast) }, Ok(Removed));
    RETIRE
        .acknowledge(RETIRE.observe(mapping.mapping()).unwrap().unwrap())
        .unwrap();
    original.close();
    assert!(!original.returned());
    signal(Step::Leave);
    smp::finish_shared();
    assert!(original.returned());
    assert!(!third.returned());
    assert_eq!(
        unsafe { owner.begin_prune(addr, Fast) },
        Err(nest::Error::Table(TableError::State))
    );
    third.close();
    shared_third::advance(5);
    assert!(third.returned());

    let second_view =
        unsafe { owner.map(Placement::Standalone, second_addr, &SECOND, second, Fast) }.unwrap();
    assert_eq!(SECOND.observe(), Ok(None));
    assert_eq!(
        unsafe { owner.advance_projection(second_view, Fast) },
        Ok(Active)
    );
    unsafe { ((VA + PAGE) as *mut u64).write_volatile(WORD + 1) };
    assert_eq!(
        unsafe { ((VA + PAGE) as *const u64).read_volatile() },
        WORD + 1
    );
    owner.nest().begin_unmap(second_view.mapping()).unwrap();
    assert_eq!(
        unsafe { owner.advance_projection(second_view, Fast) },
        Ok(Removed)
    );

    let closing = map(owner, Placement::Standalone);
    close_cell(&object, cell);
    assert_eq!(
        owner.nest().observe_projection(closing).unwrap().phase,
        nest::ProjectionPhase::Active
    );
    assert!(matches!(
        unsafe {
            owner.share_installed_context::<SHARE_VIEWS, SHARE_MEMBERS, SHARE_TURNS>(
                owner
                    .prepare_shared_offer::<SHARE_VIEWS, SHARE_MEMBERS>()
                    .unwrap(),
                smp::peer(),
                &mut *(&raw mut CLOSED_CELL_OFFER),
            )
        },
        Err(nest::Error::Shut)
    ));
    assert_eq!(
        unsafe { owner.advance_projection(closing, Fast) },
        Ok(Removed)
    );
    let after = unsafe {
        owner.share_installed_context::<SHARE_VIEWS, SHARE_MEMBERS, SHARE_TURNS>(
            owner
                .prepare_shared_offer::<SHARE_VIEWS, SHARE_MEMBERS>()
                .unwrap(),
            smp::peer(),
            &mut *(&raw mut AFTER_REJECTION),
        )
    }
    .unwrap();
    after.close();
    assert!(after.returned());

    refund_cell(home, object, authority, cell, allocation, physical);
    assert_eq!(tree.allowance.balance(), Ok(balance));
    limen_server::metal::platform::boot::treaty::write(
        "PASS shared-root harts=3 delayed-break=1 delayed-make=1 remote-write-fault=1 unit-resume=1 ipi-stop=1 delayed-unmap=1 reject-concurrent-edit=1 retained-edit-input=1 reject-changed-set=1 reject-revoked-grant=1 reject-closed-cell=1 refund=1\n",
    );
}
