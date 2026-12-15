//! One installed root, one ordinary Projection, four harts and an actual Unit.
use super::*;
use core::sync::atomic::{
    AtomicUsize,
    Ordering::{Acquire, Release},
};
use guest::execution::Resident;
use limen_server::cross::admission;
use limen_server::cross::continuation::Current;
use limen_server::cross::continuation::ending;
use limen_server::cross::custody::internal::{Custody, SharedAssociations, SharedPeers};
use limen_server::cross::occupancy::Error as OccupancyError;
use limen_server::cross::occupancy::entry as occupancy_entry;
use limen_server::cross::occupancy::leave as occupancy_leave;
use metal::model::{ByteOffset, ByteRange, PageCount, PageSize};
use {
    limen_server::{
        basis::{
            cage::{CageOwner, ObjectProgress, ObjectSlot, Published},
            cell::{
                self, CellId, CellObject, CellPermit, CellReturn, Rights, UseReceiver, UseStorage,
            },
            unit::End,
        },
        utils::allocator::treaty::AllocationId,
    },
    metal::{
        description::treaty::devicetree::DeviceTree, memory::mmu::internal::Peer as HartPeer,
        processor::treaty::RiscvCpus,
    },
};

#[path = "../../../../../../basis/ordinary_ram/allocation.rs"]
mod allocation;
#[path = "../../../../../../basis/ordinary_ram/closing.rs"]
mod closing;

static CELL_HOME: CageStorage = CageStorage::new();
pub(super) static CELL_OBJECT: ObjectSlot<CellObject> = ObjectSlot::new();
pub(super) static RETURN: CellReturn = CellReturn::new();
static PHYSICAL: HoldingSlot<CellPermit> = HoldingSlot::new();
static ALLOC: AllocationConstruction = AllocationConstruction::new();
static SPEND: InitialSpend = InitialSpend::for_cells();

#[inline(never)]
pub(super) fn publish_cell(
    tree: &Tree<'_>,
    slot: &'static CellStorage,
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

#[inline(never)]
fn refund_cell(
    home: CageOwner,
    object: Published<CellObject>,
    authority: pend::HoldingAccess<CellPermit>,
    cell: CellId,
    allocation: AllocationId,
    physical: PhysicalRange,
    supply: &'static PendPool<CellPermit>,
) {
    authority.release().unwrap();
    cell_access::root(supply, &object, authority.pend_id())
        .reclaim(Fast)
        .unwrap();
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
    PreparePeers = 1,
    PeersReady,
    PeerYielded,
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

type Grant = pend::HoldingAccess<nest::DeckPermit>;
type FundPeer = limen_server::cross::occupancy::charge::entry::verification::Target;
static FUND_PEER_RETURN: limen_server::utils::sync::treaty::TurnLock<
    Option<QualifiedRoot<CellPage>>,
> = limen_server::utils::sync::treaty::TurnLock::new(None);
pub(super) struct Peer {
    deck: nest::DeckId,
    pub(super) binding: limen_server::cross::custody::internal::Binding,
    pub(super) original: &'static HartPeer,
    firmware: core::ops::Range<usize>,
    pub(super) permit: Grant,
    satp: Context,
    charge_target: Option<FundPeer>,
    pub(super) service_supplies: ServiceSupplies,
}

impl Peer {
    pub(super) fn firmware(&self) -> core::ops::Range<usize> {
        self.firmware.clone()
    }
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
    super::user::check_ipi(current, &shared_stop::TRAP);
    let mut original = super::user_timer::take_lines(current);
    super::user_irq::check(
        current,
        &shared_stop::TRAP,
        &original.description,
        original.external.take().unwrap(),
    );
    super::user::check_timer(
        current,
        &shared_stop::TRAP,
        original.clock,
        &mut original.timer,
    );

    super::rooted_fund::retain_timer(current, original.timer, original.clock);
    let pending = super::user::before_yield(current, &shared_stop::TRAP);
    let output = super::user::boot_words_on_peer(current);
    current.yield_now().unwrap();
    assert_eq!(current.processor(), smp::peer());
    super::user::after_yield(current, &shared_stop::TRAP, pending);
    super::user::boot_words_after_dispatch(current, output);
    read_only();
    WORD
}

pub(super) fn on_peer(mut input: Peer, execution: &'static Resident) {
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
    unsafe { shared_stop::TRAP.install() }.unwrap();
    super::user::check_unit(execution, input.deck, input.binding, input.permit);
    super::routed::check_route(
        execution,
        input.binding,
        input.permit,
        input.service_supplies.0,
    );
    super::routed::check_submit(
        execution,
        input.binding,
        input.permit,
        (input.service_supplies.0, input.service_supplies.1),
    );
    super::routed::check_recall_wait(
        execution,
        input.binding,
        input.permit,
        input.service_supplies.0,
    );

    super::routed::sign::check(
        execution,
        input.binding,
        input.permit,
        input.service_supplies.0,
        input.service_supplies.2,
    );
    super::routed::copy::check(execution, &input);
    super::user_timer::check_and_supply(execution, &input, &shared_stop::TRAP);
    let receiver =
        unsafe { metal::interrupt::treaty::reception::ipi::Receiver::admit(smp::peer()) }.unwrap();
    let mut software = Some(receiver);
    super::user_timer::with_timer_and_external(|timer, line, tree| {
        super::user_plic::check(
            execution,
            &input,
            &shared_stop::TRAP,
            tree,
            line,
            timer,
            &mut software,
        )
    });
    super::user_timer::with_timer(|timer| {
        super::user_doorbell::check(
            execution,
            &input,
            &shared_stop::TRAP,
            timer,
            software.take().unwrap(),
        )
    });
    // The third hart must read the original word before run_unit writes it.
    signal(Step::PreparePeers);
    wait(Step::PeersReady);
    let unit = unsafe {
        limen_server::cross::founding::create_with_context_permit(
            &execution.units,
            run_unit,
            input.binding,
            input.permit,
            None,
        )
    }
    .unwrap();
    admission::submit(&execution.units, &execution.room, unit).unwrap();
    let dispatch = |phase| {
        let occupied = occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
        )
        .unwrap()
        .unwrap();
        assert_eq!(occupied.unit(), unit);
        assert_eq!(execution.units.lifecycle(unit), Ok(phase));
        occupancy_leave::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            occupied,
        )
        .unwrap();
    };
    dispatch(limen_server::basis::unit::Lifecycle::Living);
    signal(Step::PeerYielded);

    wait(Step::CheckBreak);
    assert!(matches!(
        occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Err(OccupancyError::Nest(nest::Error::Busy))
    ));
    assert!(installation.synchronize().unwrap());
    signal(Step::BreakFenced);
    wait(Step::CheckMake);
    assert!(installation.synchronize().unwrap());
    signal(Step::MakeFenced);
    wait(Step::ResumeUnit);
    read_only();
    dispatch(limen_server::basis::unit::Lifecycle::Ending);
    ending::finish_end(&execution.units, &execution.room, unit).unwrap();
    assert_eq!(
        execution.units.reap(unit),
        Ok(End::Returned { value: WORD })
    );
    let charge_target = input.charge_target.take().unwrap();
    let returned = super::rooted_fund::check(execution, &input, &mut installation, charge_target);
    FUND_PEER_RETURN
        .acquire(|slot| assert!(slot.replace(returned).is_none()))
        .unwrap();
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
pub(super) fn check(
    owner: &mut Custody<'_, '_>,
    tree: &Tree<'_>,
    boot: &Boot<'_>,
    range: PhysicalRange,
    permit: Grant,
    supply: &'static PendPool<CellPermit>,
    flat_supply: &'static PendPool<FlatPermit>,
    reserve_supply: &'static PendPool<NestReserve>,
    service_supplies: ServiceSupplies,
) {
    use nest::{
        Placement,
        ViewProgress::{Active, Pending, Removed},
    };
    use shared_peers::Step as PeerStep;
    super::user::appoint_boot_words(owner);
    static mut PEERS: SharedPeers<SHARE_PEERS> = SharedPeers::new();
    owner
        .supply_shared_peers(unsafe { &mut *(&raw mut PEERS) })
        .map_err(|(error, _)| error)
        .unwrap();
    assert!(matches!(
        owner.prepare_shared_offer::<SHARE_VIEWS, SHARE_MEMBERS, 0>(&mut SharedAssociations::new()),
        Err(nest::Error::Capacity)
    ));
    let mut associations = SharedAssociations::<SHARE_ASSOCIATIONS>::new();
    static ACCESS: UseReceiver = UseReceiver::new();
    static SECOND: UseReceiver = UseReceiver::new();
    static mut ACCESSES: UseStorage<2> = UseStorage::new();
    static mut SLOT: MaybeUninit<CellStorage> = MaybeUninit::uninit();
    static mut PEER: MaybeUninit<HartPeer> = MaybeUninit::uninit();
    static PROTECT: nest::ProtectCompletion = nest::ProtectCompletion::new();
    static RETIRE: nest::MemoRetirement = nest::MemoRetirement::new();
    static RESERVE: HoldingSlot<NestReserve> = HoldingSlot::new();
    static mut STALE_OFFER: MaybeUninit<HartPeer> = MaybeUninit::uninit();
    static mut REVOKED_OFFER: MaybeUninit<HartPeer> = MaybeUninit::uninit();
    static mut CLOSED_CELL_OFFER: MaybeUninit<HartPeer> = MaybeUninit::uninit();
    static mut AFTER_REJECTION: MaybeUninit<HartPeer> = MaybeUninit::uninit();
    let start = BASE + (PAGES as u64 - 2) * PAGE;
    let balance = tree.allowance.balance().unwrap();
    let slot = unsafe {
        (&mut *(&raw mut SLOT)).write(CellStorage::for_ordinary(&mut *(&raw mut ACCESSES)).unwrap())
    };
    let physical = extent(start, start + 2 * PAGE);
    let (home, object, cell, allocation) = publish_cell(tree, slot, physical);
    let request = cell::UseRequest::for_admitted(
        owner.context(),
        owner.qualification().id(),
        Rights::READ_WRITE,
    );
    let full = ByteRange::new(ByteOffset::new(0), ByteOffset::new(2 * PAGE)).unwrap();
    let (authority, _) = object
        .issue_access(RootSupply::new(supply, &PHYSICAL), full, request, Fast)
        .unwrap();
    let bytes = ByteRange::new(ByteOffset::new(0), ByteOffset::new(PAGE)).unwrap();
    let addr = InternalAddress::new(VA);
    let map = |owner: &mut Custody<'_, '_>, placement| {
        let access = ACCESS.prepare(authority, bytes, request, Fast).unwrap();
        let view = unsafe { owner.map(placement, addr, &ACCESS, access, Fast) }.unwrap();
        assert_eq!(unsafe { owner.advance_projection(view, Fast) }, Ok(Active));
        view
    };
    let interval = limen_server::basis::nest::logical_range(addr.range(bytes.length()).unwrap());
    let (reserve, revoker) = owner
        .reserve_issuer()
        .issue_reserve(RootSupply::new(reserve_supply, &RESERVE), interval, Fast)
        .unwrap();
    let span = owner
        .reserve_span_authorized(interval, reserve, Fast)
        .unwrap();
    let underfunded = owner
        .prepare_shared_offer::<SHARE_VIEWS, SHARE_MEMBERS, _>(&mut associations)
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
        .prepare_shared_offer::<SHARE_VIEWS, SHARE_MEMBERS, _>(&mut associations)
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
        owner.nest().observe_view(revoked).unwrap().phase,
        nest::ViewPhase::Active
    );
    assert!(matches!(
        unsafe {
            owner.share_installed_context::<SHARE_VIEWS, SHARE_MEMBERS, SHARE_TURNS>(
                owner
                    .prepare_shared_offer::<SHARE_VIEWS, SHARE_MEMBERS, _>(&mut associations)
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
    reserve_root(owner, reserve_supply, reserve.pend_id())
        .reclaim(Fast)
        .unwrap();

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
                .prepare_shared_offer::<SHARE_VIEWS, SHARE_MEMBERS, _>(&mut associations)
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
                    .prepare_shared_offer::<SHARE_VIEWS, SHARE_MEMBERS, _>(&mut associations)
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
    let mut alternate = Tree {
        first_slot: 4 * CAPACITY,
        allowance: tree.allowance,
        handle: tree.handle,
        nodes: [None; CAPACITY],
        count: 0,
    };
    let node = prepare_working_tree(&mut alternate, boot, range, None, &REPLACEMENT);
    let target_physical = node.store.material(node.id).unwrap().1.start();
    let native = Context::paged(FORMAT, target_physical).unwrap();
    let root = unsafe { QualifiedRoot::prepare(node.store, node.id, Fast) }.unwrap();

    let charged = tree.allowance.balance().unwrap();
    smp::start_shared(Peer {
        deck: owner.context(),
        binding: owner.execution_binding(),
        original,
        firmware: boot.device_tree().unwrap(),
        permit,
        satp: Context::current().unwrap(),
        charge_target: Some(FundPeer {
            root,
            native,
            witness: REPLACEMENT.0[0],
            kernel_word: WITNESS.0[0],
            address: ALIAS as usize,
        }),
        service_supplies,
    });
    let mut notifications = metal_riscv64::interrupt::ipi::SendState::FRESH;
    shared_stop::notify_plic_user(boot, &mut notifications);
    shared_stop::notify_published_user(boot, &mut notifications);
    wait(Step::PreparePeers);
    let third = shared_peers::start(owner, boot, 0);
    let fourth = shared_peers::start(owner, boot, 1);
    signal(Step::PeersReady);
    shared_stop::notify_user(boot, &mut notifications);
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
            owner.nest().observe_view(view).unwrap().rights,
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
    shared_peers::advance(0, PeerStep::Break);
    // Every already-installed hart fenced. The fourth had claimed before
    // Break but had not installed the root; it still owes this exact fence.
    assert_eq!(unsafe { owner.advance_projection(view, Fast) }, Ok(Pending));
    assert_eq!(PROTECT.observe(ticket), Ok(None));
    assert_eq!(tree.allowance.balance(), Ok(charged));
    shared_peers::advance(1, PeerStep::Install);
    assert_eq!(unsafe { owner.advance_projection(view, Fast) }, Ok(Pending));
    assert_eq!(PROTECT.observe(ticket), Ok(None));
    shared_peers::advance(1, PeerStep::Break);
    assert_eq!(unsafe { owner.advance_projection(view, Fast) }, Ok(Pending));
    assert_eq!(unsafe { owner.advance_projection(view, Fast) }, Ok(Pending));
    assert_eq!(PROTECT.observe(ticket), Ok(None));
    signal(Step::CheckMake);
    wait(Step::MakeFenced);
    assert_eq!(unsafe { owner.advance_projection(view, Fast) }, Ok(Pending));
    assert_eq!(PROTECT.observe(ticket), Ok(None));
    shared_peers::advance(0, PeerStep::Make);
    assert_eq!(unsafe { owner.advance_projection(view, Fast) }, Ok(Pending));
    shared_peers::advance(1, PeerStep::Make);
    assert_eq!(unsafe { owner.advance_projection(view, Fast) }, Ok(Active));
    let result = PROTECT.observe(ticket).unwrap().unwrap();
    assert_eq!(result, nest::ProtectOutcome::Applied(ticket));
    PROTECT.acknowledge(result).unwrap();
    read_only();
    signal(Step::ResumeUnit);
    shared_stop::stop(boot, original, &mut notifications);
    wait(Step::UnitEnded);
    owner.nest().begin_unmap(mapping.mapping()).unwrap();
    for _ in 0..2 {
        assert_eq!(unsafe { owner.advance_projection(view, Fast) }, Ok(Pending));
        assert_eq!(RETIRE.observe(mapping.mapping()), Ok(None));
        assert!(
            owner
                .nest()
                .memo_at(owner.id(), limen_server::basis::nest::logical_address(addr))
                .unwrap()
                .is_some()
        );
        assert_eq!(tree.allowance.balance(), Ok(charged));
    }
    signal(Step::CheckUnmap);
    wait(Step::UnmapFenced);
    assert_eq!(unsafe { owner.advance_projection(view, Fast) }, Ok(Pending));
    assert_eq!(RETIRE.observe(mapping.mapping()), Ok(None));
    shared_peers::advance(0, PeerStep::Unmap);
    assert_eq!(unsafe { owner.advance_projection(view, Fast) }, Ok(Pending));
    shared_peers::advance(1, PeerStep::Unmap);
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
    shared_peers::advance(0, PeerStep::Withdraw);
    assert!(third.returned());
    assert!(!fourth.returned());
    assert_eq!(
        unsafe { owner.begin_prune(addr, Fast) },
        Err(nest::Error::Table(TableError::State))
    );
    fourth.close();
    shared_peers::advance(1, PeerStep::Withdraw);
    assert!(fourth.returned());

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
    closing::close_shared(
        &object,
        cell,
        &RETURN,
        PageCount::new(2),
        PageSize::new(PAGE).unwrap(),
        flat_supply,
    );
    assert_eq!(
        owner.nest().observe_view(closing).unwrap().phase,
        nest::ViewPhase::Active
    );
    assert!(matches!(
        unsafe {
            owner.share_installed_context::<SHARE_VIEWS, SHARE_MEMBERS, SHARE_TURNS>(
                owner
                    .prepare_shared_offer::<SHARE_VIEWS, SHARE_MEMBERS, _>(&mut associations)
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
                .prepare_shared_offer::<SHARE_VIEWS, SHARE_MEMBERS, _>(&mut associations)
                .unwrap(),
            smp::peer(),
            &mut *(&raw mut AFTER_REJECTION),
        )
    }
    .unwrap();
    after.close();
    assert!(after.returned());

    let root = FUND_PEER_RETURN
        .acquire(|slot| slot.take().unwrap())
        .unwrap();
    assert_eq!(root.id(), node.id);
    let mut retirement = root.begin_retirement(Fast).ok().unwrap();
    assert!((0..(CAPACITY * 8 + 4)).any(|_| {
        retirement.advance(Fast).unwrap() == metal::memory::mmu::table::TableProgress::Complete
    }));
    refund_cell(home, object, authority, cell, allocation, physical, supply);
    assert_eq!(tree.allowance.balance(), Ok(balance));
    metal::boot::treaty::write(
        "PASS shared-root harts=4 prepaid-peers=3 delayed-break=1 delayed-make=1 remote-write-fault=1 unit-resume=1 ipi-stop=1 delayed-unmap=1 reject-concurrent-edit=1 retained-edit-input=1 reject-changed-set=1 reject-revoked-grant=1 reject-closed-cell=1 refund=1\n",
    );
    metal::boot::treaty::write("PASS shared-root-window claimed-bare=1 installed-before-ack=1\n");
}
