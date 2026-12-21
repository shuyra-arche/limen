//! Native UEFI device Context, with a Cell-funded table and two generations
//! of fixture-owned ordinary RAM behind the same four-byte EDU transfer.
#[path = "../../../basis/mapping/retirement_owner.rs"]
mod retirement_owner;
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use guest::command::{CommandControl, Direction};
use limen_server::basis::cage::{CageStorage, CloseProgress, ObjectProgress, ObjectSlot};
use limen_server::basis::mapping::{DeckClose, DeckPublication};
use limen_server::basis::mapping::{DeckOperation, DeckRights, ViewStorage};
use limen_server::custody::external::{
    self, Custody, RequesterAssociation, RequesterProgress, RequesterSlot,
};
use limen_server::{
    basis::{
        mapping::{
            self, DeckPermit, DeckStorage, MemoRetirement, MemoStorage, NestClose, NestId,
            NestStorage, Progress, SpanStorage, ViewProgress, ViewRetirement,
        },
        material::{CellObject, CellPermit, CellReturn, CellStorage, Rights, grip},
        pend::{HoldingAccess, HoldingSlot, PendPool, RootSupply, initial::InitialSpend},
    },
    entry::boot::{Boot, Condition, Retirement},
    utils::{
        allocator::treaty::{AllocationConstruction, Allowance, Config},
        sync::treaty::TurnMode::Fast,
    },
};
use metal::model::{
    ByteLength, ByteOffset, ExternalAddress, InternalAddress, PhysicalAddress, PhysicalRange,
};
use uefi::Status;
use {limen_server::basis::material::table::CellPage, metal::memory::mmu::external::table::Root};

#[path = "../../../basis/ordinary_ram/authority.rs"]
mod cell_authority;
#[path = "../../../basis/ordinary_ram/supply.rs"]
mod cell_supply;
#[path = "external_material.rs"]
mod material;
#[path = "../../../entry/boot/material/memory.rs"]
mod memory;
#[path = "../../../basis/ordinary_ram/shared.rs"]
mod ordinary_ram;
#[path = "../../../basis/pend/supply.rs"]
mod pend_supply;
#[path = "../../../entry/boot/material/window.rs"]
mod window;

const PAGE: u64 = 4096;
const IOVA: u64 = 0x10_0000;
const WORD: u32 = 0x278c_d14b;

static WINDOW: window::Window<32> = window::Window::new();
static mut BUDGET: Option<Allowance> = None;
static mut STORAGE: MaybeUninit<NestStorage> = MaybeUninit::uninit();
static mut DECKS: DeckStorage<1> = DeckStorage::new();
static mut SPANS: SpanStorage<1> = SpanStorage::new();
static mut MEMOS: MemoStorage<1> = MemoStorage::new();
static mut VIEWS: ViewStorage<1> = ViewStorage::new();
static CONTROL: HoldingSlot<NestId> = HoldingSlot::new();
static mut MANAGEMENT_SUPPLY: pend_supply::Storage<NestId> = pend_supply::Storage::new();
static ADMIN: HoldingSlot<DeckPermit> = HoldingSlot::new();
static mut DECK_SUPPLY: pend_supply::Storage<DeckPermit> = pend_supply::Storage::new();
static HOME: CageStorage = CageStorage::new();
static CLOSE: NestClose = NestClose::new();
static DECK_CLOSE: DeckClose = DeckClose::new();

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
                allocations: 12,
                returns: 12,
                allowances: 1,
                edits: 128,
            },
            10 * PAGE,
            budget,
            &mut [],
        )
    }
    .unwrap()
    .unwrap();
    (budget.as_ref().unwrap(), start)
}

// One original EDU per image. Delay acknowledgement after real completion
// so the pending interval is observable even on a fast machine.
pub(crate) struct Endpoint<D>(pub(crate) D);
static HOLD_DRAIN: AtomicBool = AtomicBool::new(false);
static DEVICE_DONE: AtomicBool = AtomicBool::new(false);
static SUBMISSIONS: AtomicUsize = AtomicUsize::new(0);

unsafe impl<D: CommandControl> CommandControl for Endpoint<D> {
    fn supports(&self, start: u64, bytes: u64, direction: Direction) -> bool {
        self.0.supports(start, bytes, direction)
    }

    unsafe fn submit(&mut self, start: u64, bytes: u64, direction: Direction) -> bool {
        assert!(unsafe { self.0.submit(start, bytes, direction) });
        SUBMISSIONS.fetch_add(1, SeqCst);
        // Lose the write acknowledgement only after the real EDU issue.
        direction == Direction::ReadMemory
    }
}
unsafe impl<D: CommandControl> metal::memory::access::treaty::Drain for Endpoint<D> {
    fn drained(&mut self) -> bool {
        let done = self.0.drained();
        DEVICE_DONE.store(done, SeqCst);
        done && !HOLD_DRAIN.load(SeqCst)
    }
}

fn wait(
    owner: &mut Custody,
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
    nest: &'static NestStorage,
    management: HoldingAccess<NestId>,
    admin: HoldingAccess<DeckPermit>,
    deck: mapping::DeckId,
    withdrawal_error: Option<mapping::Error>,
}

#[inline(never)]
fn transfer<D: CommandControl>(
    owner: &mut Custody,
    grants: &Grants,
    source: &'static RequesterSlot,
    allowance: &Allowance,
    target: PhysicalRange,
    slot: &'static CellStorage,
    direction: Direction,
    close_parent: bool,
    supply: &'static PendPool<CellPermit>,
) -> RequesterAssociation {
    static CELL_HOME: CageStorage = CageStorage::new();
    static CELL_OBJECT: ObjectSlot<CellObject> = ObjectSlot::new();
    static CELL_RETURN: CellReturn = CellReturn::new();
    static PHYSICAL: HoldingSlot<CellPermit> = HoldingSlot::new();
    static ALLOCATIONS: [AllocationConstruction; 2] = [const { AllocationConstruction::new() }; 2];
    static READ: InitialSpend = InitialSpend::for_executable_cells();
    static WRITE: InitialSpend = InitialSpend::for_cells();
    static INPUT: grip::Palm = grip::Palm::new();
    static MAP: MemoRetirement = MemoRetirement::new();
    static VIEW: ViewRetirement = ViewRetirement::new();
    let before = allowance.balance().unwrap();
    let read = direction == Direction::ReadMemory;
    let home = CELL_HOME.create().unwrap();
    let image = WORD.to_le_bytes();
    let (object, cell, allocation) = unsafe {
        ordinary_ram::publish_shared(
            allowance,
            target,
            memory::mapped,
            slot,
            if read { &READ } else { &WRITE },
            &ALLOCATIONS[usize::from(!read)],
            &home,
            &CELL_OBJECT,
            &CELL_RETURN,
            read.then_some(image.as_slice()),
        )
    };
    let deck = grants.deck;
    let cancelled = source.reserve(deck).unwrap();
    assert_eq!(source.reserve(deck), Err(mapping::Error::Busy));
    assert_eq!(source.association(), Ok(None));
    source.cancel_reservation(cancelled).unwrap();
    let reserve = source.reserve(deck).unwrap();
    assert_ne!(cancelled, reserve);
    assert_eq!(
        source.cancel_reservation(cancelled),
        Err(mapping::Error::Gone)
    );
    let rights = if read { Rights::READ } else { Rights::WRITE };
    let bytes = ByteOffset::new(0).range(target.length()).unwrap();
    let request = grip::Spec::for_pier(deck, source.id(), rights);
    let (physical, _) = object
        .issue_access(RootSupply::new(supply, &PHYSICAL), bytes, request, Fast)
        .unwrap();
    let access = INPUT.prepare(physical, bytes, request, Fast).unwrap();
    // The old reservation has the same source and Deck. Its generation
    // cannot claim this access or occupy the device's only effect slot.
    assert_eq!(
        owner.map_reserved(
            grants.management,
            grants.admin,
            source,
            cancelled,
            ExternalAddress::new(IOVA),
            &INPUT,
            access,
            Fast,
        ),
        Err(mapping::Error::Gone)
    );
    assert_eq!(INPUT.observe(), Ok(Some(access)));
    assert_eq!(source.association(), Ok(None));
    let view = owner
        .map_reserved(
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
    assert_eq!(INPUT.observe(), Ok(None));
    let admitted = grants.nest.observe_view(view).unwrap();
    assert_eq!(admitted.access(), access);
    assert_eq!(admitted.phase(), mapping::ViewPhase::Active);
    assert_eq!(source.association(), Ok(None));
    let exclusion = owner.prepay_requester_exclusion(view, source).unwrap();
    assert_eq!(
        grants.nest.settle_requester_exclusion(exclusion, source),
        Err(mapping::Error::Busy)
    );
    grants
        .nest
        .observe_retirement(view.memo(), &MAP, Fast)
        .unwrap();
    grants
        .nest
        .observe_view_retirement(view, 1, &VIEW, Fast)
        .unwrap();
    assert!(
        owner
            .bind_reserved_requester(view, grants.admin, source, reserve, u32::MAX, Fast)
            .is_err()
    );
    let original = owner
        .bind_reserved_requester(view, grants.admin, source, reserve, 1, Fast)
        .unwrap();
    assert_eq!(original.id(), reserve);
    assert_eq!(source.association(), Ok(Some(original)));
    assert_eq!(
        source.cancel_reservation(reserve),
        Err(mapping::Error::Gone)
    );
    wait(owner, original, source, RequesterProgress::Installed);
    {
        let denied = if read {
            Direction::WriteMemory
        } else {
            Direction::ReadMemory
        };
        assert_eq!(
            unsafe {
                guest::command::submit::<Endpoint<D>>(
                    owner,
                    original,
                    source,
                    ByteLength::new(4),
                    denied,
                    external::RequesterMembers::Primary,
                    Fast,
                )
            },
            Err(mapping::Error::Scope)
        );
    }
    let root = owner.observe_deck(deck).unwrap().root.unwrap();
    let held = allowance.balance().unwrap();
    let submissions = SUBMISSIONS.load(SeqCst);
    HOLD_DRAIN.store(true, SeqCst);
    DEVICE_DONE.store(false, SeqCst);
    assert_eq!(
        unsafe {
            guest::command::submit::<Endpoint<D>>(
                owner,
                original,
                source,
                ByteLength::new(4),
                direction,
                external::RequesterMembers::Primary,
                Fast,
            )
        },
        if read {
            Ok(())
        } else {
            Err(mapping::Error::State)
        }
    );
    source.begin_unbind(original).unwrap();
    assert_eq!(
        unsafe {
            guest::command::submit::<Endpoint<D>>(
                owner,
                original,
                source,
                ByteLength::new(4),
                direction,
                external::RequesterMembers::Primary,
                Fast,
            )
        },
        Err(mapping::Error::Shut)
    );
    if close_parent {
        // Closing new admission must preserve the already accepted command,
        // its original native withdrawal and every original return receiver.
        source.qualification().close().unwrap();
        assert_eq!(source.reserve(deck), Err(mapping::Error::Shut));
        assert_eq!(
            owner.observe_deck(deck).unwrap().phase,
            mapping::Phase::Living
        );
        grants.nest.shut_empty(grants.management, Fast).unwrap();
    }
    grants.nest.begin_unmap(view.memo()).unwrap();
    assert_eq!(MAP.observe(view.memo()), Ok(None));
    assert_eq!(VIEW.observe(view), Ok(None));
    // Closing and an actual device completion still owe the independent
    // endpoint acknowledgement. Neither the tree nor the data can return.
    for _ in 0..5_000_000 {
        assert_eq!(
            owner.advance_requester(original, source, Fast),
            Ok(RequesterProgress::Pending)
        );
        if DEVICE_DONE.load(SeqCst) {
            break;
        }
    }
    assert!(DEVICE_DONE.load(SeqCst));
    let retained = |owner: &mut Custody| {
        assert_eq!(source.association(), Ok(Some(original)));
        assert!(matches!(source.detach_drain(), Err(mapping::Error::Busy)));
        assert_eq!(owner.observe_deck(deck).unwrap().root, Some(root));
        assert_eq!(owner.advance_view(view, Fast), Ok(ViewProgress::Pending));
        assert_eq!(
            grants.nest.settle_requester_exclusion(exclusion, source),
            Err(mapping::Error::Busy)
        );
        assert_eq!(MAP.observe(view.memo()), Ok(None));
        assert_eq!(VIEW.observe(view), Ok(None));
        assert_eq!(allowance.balance(), Ok(held));
    };
    retained(owner);
    HOLD_DRAIN.store(false, SeqCst);
    // First step starts the original withdrawal, even if its acknowledgement
    // is lost. Rechecking the owner here also excludes an early refund.
    let withdrawal = owner.advance_requester(original, source, Fast);
    if read && let Some(error) = grants.withdrawal_error {
        assert_eq!(withdrawal, Err(error));
    } else {
        assert_eq!(withdrawal, Ok(RequesterProgress::Pending));
    }
    retained(owner);
    wait(owner, original, source, RequesterProgress::Returned);
    assert_eq!(source.association(), Ok(None));
    assert_eq!(source.begin_unbind(original), Err(mapping::Error::Gone));
    assert_eq!(SUBMISSIONS.load(SeqCst), submissions + 1);
    assert_eq!(
        owner.advance_requester(original, source, Fast),
        Err(mapping::Error::Gone)
    );
    assert_eq!(owner.advance_view(view, Fast), Ok(ViewProgress::Removed));
    VIEW.acknowledge(VIEW.observe(view).unwrap().unwrap())
        .unwrap();
    MAP.acknowledge(MAP.observe(view.memo()).unwrap().unwrap())
        .unwrap();
    grants
        .nest
        .settle_requester_exclusion(exclusion, source)
        .unwrap();
    assert_eq!(
        grants.nest.settle_requester_exclusion(exclusion, source),
        Err(mapping::Error::Gone)
    );
    physical.release().unwrap();
    cell_authority::root(supply, &object, physical.pend_id())
        .reclaim(Fast)
        .unwrap();
    object.revoke(Fast).unwrap();
    assert!((0..16).any(|_| object.advance(Fast).unwrap() == ObjectProgress::Detached));
    let returned = CELL_OBJECT.returned().unwrap().unwrap();
    let custody = returned.take().unwrap();
    assert_eq!(custody.id(), cell);
    custody.release(Fast).ok().unwrap();
    returned.retire(Fast).unwrap();
    home.begin_close().unwrap();
    assert!((0..16).any(|_| home.advance_close(Fast).unwrap() == CloseProgress::Retired));
    assert_eq!(CELL_RETURN.observe(), Ok(Some(cell)));
    let mut retired = None;
    unsafe { CELL_RETURN.retire(cell, &mut retired, Fast) }.unwrap();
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

pub(crate) fn check<
    D: CommandControl,
    C: external::RequesterProvider<Format = crate::ExternalFormat>,
>(
    boot: &Boot<'_>,
    source: &'static RequesterSlot,
    format: crate::ExternalFormat,
    slot: &'static mut external::RootSlot<CellPage, C>,
) {
    let original = core::ptr::from_ref(slot);
    let mut storage = Some(slot);
    let owner = check_via::<D>(
        boot,
        source,
        format,
        None,
        |nest, management, root, initial, rights| {
            let slot = storage.take().expect("unoccupied root slot");
            unsafe {
                external::attach_provided(nest, management, root, slot, initial, rights, Fast)
            }
            .map_err(|((root, returned), error)| {
                assert!(core::ptr::eq(original, returned));
                storage = Some(returned);
                (root, error)
            })
        },
    );
    let returned = owner
        .reclaim_root_slot::<C>()
        .ok()
        .expect("retired original tree");
    assert!(core::ptr::eq(original, returned));
}

type OriginalRoot = Root<CellPage, crate::ExternalFormat>;
type Attached = (
    Custody,
    HoldingAccess<DeckPermit>,
    limen_server::basis::pend::BranchRevoker,
);

pub(crate) fn check_via<D: CommandControl>(
    boot: &Boot<'_>,
    source: &'static RequesterSlot,
    format: crate::ExternalFormat,
    withdrawal_error: Option<mapping::Error>,
    mut attach: impl FnMut(
        &'static NestStorage,
        HoldingAccess<NestId>,
        OriginalRoot,
        DeckPublication,
        DeckRights,
    ) -> Result<Attached, (OriginalRoot, mapping::Error)>,
) -> Custody {
    static mut DATA: MaybeUninit<CellStorage> = MaybeUninit::uninit();
    static mut ACCESSES: grip::Pool<1> = grip::Pool::new();
    let (allowance, start) = prepare_ram(boot);
    let baseline = allowance.balance().unwrap();
    let funding = unsafe {
        cell_supply::fund(
            allowance,
            memory::extent(start + 14 * PAGE, start + 16 * PAGE),
            memory::mapped,
        )
    };
    let supply = funding.pend;
    let management_funding = unsafe {
        (&mut *(&raw mut MANAGEMENT_SUPPLY)).fund(
            allowance,
            memory::extent(start + 16 * PAGE, start + 18 * PAGE),
            memory::mapped,
        )
    };
    let management_supply = management_funding.pend;
    let deck_funding = unsafe {
        (&mut *(&raw mut DECK_SUPPLY)).fund(
            allowance,
            memory::extent(start + 18 * PAGE, start + 20 * PAGE),
            memory::mapped,
        )
    };
    let deck_supply = deck_funding.pend;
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
    static mut ASSOCIATIONS: limen_server::basis::mapping::LinkStorage<1> =
        limen_server::basis::mapping::LinkStorage::new();
    let nest = unsafe {
        (&mut *(&raw mut STORAGE)).write(
            NestStorage::new(
                &mut *(&raw mut SPANS),
                &mut *(&raw mut MEMOS),
                &mut *(&raw mut VIEWS),
                &mut *(&raw mut DECKS),
                &mut *(&raw mut ASSOCIATIONS),
            )
            .unwrap(),
        )
    };
    static mut EXCLUSIONS: [Option<mapping::Exclusion>; 1] = [None; 1];
    nest.track_exclusions(unsafe { &mut *(&raw mut EXCLUSIONS) })
        .unwrap();
    let home = HOME.create().unwrap();
    let mapping::NestPublication {
        locator,
        management,
        object,
        ..
    } = nest
        .publish_empty(
            home.directory(),
            limen_server::basis::nest::logical_range(domain),
            RootSupply::new(management_supply, &CONTROL),
            &CLOSE,
            Fast,
        )
        .unwrap();
    let id = locator.id();
    let original_root = root.id();
    let retained_balance = allowance.balance().unwrap();
    let (root, rejected) = attach(
        nest,
        management,
        root,
        DeckPublication::new(RootSupply::new(deck_supply, &ADMIN), &DECK_CLOSE),
        DeckRights::new(&[DeckOperation::Inspect]).unwrap(),
    )
    .err()
    .expect("unsupported initial rights return the original tree");
    assert_eq!(rejected, mapping::Error::Scope);
    assert_eq!(root.id(), original_root);
    assert_eq!(DECK_CLOSE.original(), Ok(None));
    assert_eq!(allowance.balance(), Ok(retained_balance));
    let (mut owner, admin, _) = attach(
        nest,
        management,
        root,
        DeckPublication::new(RootSupply::new(deck_supply, &ADMIN), &DECK_CLOSE),
        DeckRights::new(&[
            DeckOperation::Inspect,
            DeckOperation::Shut,
            DeckOperation::Project,
            DeckOperation::Unproject,
            DeckOperation::Associate,
        ])
        .unwrap(),
    )
    .ok()
    .unwrap();
    let deck = owner.deck();
    assert_eq!(owner.observe_deck(deck).unwrap().root, Some(original_root));
    let grants = Grants {
        nest,
        management,
        admin,
        deck,
        withdrawal_error,
    };
    let slot = unsafe {
        (&mut *(&raw mut DATA)).write(CellStorage::for_general(&mut *(&raw mut ACCESSES)).unwrap())
    };
    let target = memory::extent(start + 12 * PAGE, start + 13 * PAGE);
    let first = transfer::<D>(
        &mut owner,
        &grants,
        source,
        allowance,
        target,
        slot,
        Direction::ReadMemory,
        false,
        supply,
    );
    let second = transfer::<D>(
        &mut owner,
        &grants,
        source,
        allowance,
        target,
        slot,
        Direction::WriteMemory,
        true,
        supply,
    );
    assert_ne!(first, second);
    assert_eq!(
        owner.advance_requester(first, source, Fast),
        Err(mapping::Error::Gone)
    );
    assert_eq!(owner.observe_deck(deck).unwrap().root, Some(original_root));
    nest.close_deck_authorized(admin, Fast).unwrap();
    admin.release().unwrap();
    for _ in 0..128 {
        if owner.advance_deck_retirement(deck, Fast).unwrap() == Progress::Retired {
            break;
        }
    }
    assert_eq!(nest.observe_deck(deck), Err(mapping::Error::Gone));
    DECK_CLOSE.acknowledge(nest, deck, Fast).unwrap();
    let (custody, returned) = retirement_owner::detach(&object, &CLOSE);
    custody.shut(Fast).unwrap();
    management.release().unwrap();
    assert!((0..16).any(|_| nest.locate(id).advance_retirement().unwrap() == Progress::Retired));
    custody.acknowledge(Fast).unwrap();
    retirement_owner::root(admin.pend_id(), |cursor| {
        returned.discover_root(deck_supply, cursor, 64)
    })
    .reclaim(Fast)
    .unwrap();
    retirement_owner::root(management.pend_id(), |cursor| {
        returned.discover_root(management_supply, cursor, 64)
    })
    .reclaim(Fast)
    .unwrap();
    returned.retire(Fast).unwrap();
    pages.settle();
    unsafe {
        deck_funding.finish();
        management_funding.finish();
        funding.finish();
    }
    assert_eq!(allowance.balance(), Ok(baseline));
    assert_eq!(SUBMISSIONS.load(SeqCst), 2);
    metal::boot::treaty::write("PASS external-drain held=2 lost-write-ack=1 submissions=2\n");
    metal::boot::treaty::write(
        "PASS external-nest native=1 directions=2 denied-write=1 tag-reuse=1 original-receipts=4 exact-refunds=2\n",
    );
    owner
}
