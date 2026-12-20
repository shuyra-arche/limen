//! Build an owned Sv39 successor of the real Bare boot environment.
//! The guest maps only its retained image, qualified RAM, original DTB and the major's IOMMU control window.
use limen_server::cross::custody::internal::{Custody, PreparedSharedOffer, RootCustody, Use};
use metal_riscv64::mmu::format::Descriptors;

use core::{arch::asm, mem::MaybeUninit, ptr};
use limen_server::basis::mapping::ViewStorage;
use limen_server::basis::mapping::{DeckClose, DeckPublication};
use limen_server::cross::custody::external;
use limen_server::cross::holding::{CageSource, SourceError};
use metal::memory::mmu::internal::{QualifiedRoot, Usage, map_leaf, read_private};
use metal::memory::mmu::table::TableId;

use limen_server::cross::span::{
    Error as DeliveryError, derive_reserve_to_cage, reserve_nest_span, transfer_reserve_to_cage,
};
use metal::model::{
    Alignment, ByteLength, InternalAddress, InternalRange, PhysicalAddress, PhysicalRange,
};
use {
    limen_server::{
        basis::{
            cage::{self, CageStorage, Cancel, CloseProgress},
            mapping::{
                self, DeckStorage, MemoStorage, NestReserve, NestStorage, Progress, SpanStorage,
            },
            material::{
                CellPermit, CellStorage,
                table::{CellPage, TableError, publish as publish_table_cell},
            },
            pend::{
                self, EdgeMaterial, HoldingSlot, Pend, PendPool, RecordCursor, RecordDiscovery,
                RetirementProgress, RootSupply,
                initial::{Handle, Initial, InitialSpend},
            },
            unit::UnitPermit,
        },
        entry::boot::Boot,
        units::request::Grant as RouteGrant,
        utils::{
            allocator::treaty::{
                AllocationConstruction, AllocationId, Allocator, Allowance, Config,
                LookupObservation, MappedStorage, RamPurpose, Request, Search,
                pool::{self, GroupId, GroupReceipt, GroupSlot, Pool, Retirement, Stable},
            },
            sync::treaty::{TurnAcquireError, TurnMode::Fast},
        },
    },
    metal::memory::mmu::{
        internal::riscv64::{
            context::Context,
            description::{MaximumMode, RiscvMmu},
            format::Format,
            installation::admit_context,
        },
        treaty::{LeafAccess, Memory},
    },
};

use metal::memory::mmu::internal::{OwnedBranch, OwnedTable};

type TableStore = OwnedTable<CellPage>;
type TableBranch = OwnedBranch<CellPage>;

#[path = "../../../../../../entry/boot/material/memory.rs"]
mod memory;
use memory::{extent, mapped, retirement};

#[path = "../../../../../../entry/boot/material/pool.rs"]
mod pool_material;

mod cell_access;
mod record_supply;
mod round_trip;
use limen_server::basis::hold::FlatPermit;
mod device;
mod direct_bytes;
#[path = "../../../../../../basis/ordinary_ram/control.rs"]
mod direct_control;
mod distinct;
mod external_view;
mod fault;
mod fault_delivery;
mod fixed;
mod internal_view;
mod other_deck;
mod paired_unit;
mod peer_unit;
mod rooted_fund;
#[path = "../../../../../../units/routed/mod.rs"]
mod routed;
mod shared;
mod shared_peers;
mod shared_stop;
mod smp;
mod user;
mod user_doorbell;
mod user_irq;
mod user_plic;
mod user_timer;
mod view_withdrawal;
mod window_timer;

#[path = "../../../internal/mapping.rs"]
mod mapping_tests;
use mapping_tests::{deck_authority, reserve_authority::root as reserve_root};

const PAGE: u64 = 4096;
const BASE: u64 = 0x8460_0000;
const PEND_BASE: u64 = 0x8430_0000;
// Keep the independently mapped device test window at PEND_BASE + 2..4 pages free.
const CELL_PEND_BASE: u64 = PEND_BASE + 4 * PAGE;
const FLAT_PEND_BASE: u64 = PEND_BASE + 6 * PAGE;
const EDGE_BASE: u64 = PEND_BASE + 8 * PAGE;
const MANAGEMENT_BASE: u64 = PEND_BASE + 10 * PAGE;
const DECK_BASE: u64 = PEND_BASE + 12 * PAGE;
const CONTROL_BASE: u64 = PEND_BASE + 14 * PAGE;
// The SMP fixture owns the intervening two pages at 0x8431_0000.
const PUSH_BASE: u64 = PEND_BASE + 18 * PAGE;
const PULL_BASE: u64 = PEND_BASE + 20 * PAGE;
const ROUTE_BASE: u64 = PEND_BASE + 22 * PAGE;
const SUBMISSION_BASE: u64 = PEND_BASE + 24 * PAGE;
const SIGN_BASE: u64 = PEND_BASE + 26 * PAGE;
const ROLE_BASE: u64 = PEND_BASE + 28 * PAGE;
const COPY_BASE: u64 = PEND_BASE + 30 * PAGE;
const SEGMENT_BASE: u64 = PEND_BASE + 32 * PAGE;
const SELECT_BASE: u64 = PEND_BASE + 34 * PAGE;
const READ_BASE: u64 = PEND_BASE + 36 * PAGE;
type CopyPermit = limen_server::basis::copy::Permit;
type RolePermit = limen_server::basis::pend::role::RolePermit;
type SignPermit = limen_server::basis::sign::SignPermit;

#[derive(Clone, Copy)]
struct ServiceSupplies {
    routes: &'static PendPool<RouteGrant>,
    submissions: &'static PendPool<UnitPermit>,
    signs: &'static PendPool<SignPermit>,
    roles: &'static PendPool<RolePermit>,
    copies: &'static PendPool<CopyPermit>,
    segments: &'static Pool<'static, cage::Segment>,
}

// Six one-shot working slot ranges stay disjoint from final data.
const PAGES: usize = 192;
const BACKING: usize = 16;
// Each working tree owns its image, I/O and dynamic mapping paths. Their
// actual sizes depend on the linked guest's Sv39 leaf-table boundaries.
// The shared-root RTC/PLIC witness can add four low leaf tables: the
// full 6 MiB PLIC aperture and the device's independent 4 KiB page.
// The later cross-root-entry mapping still needs its original four nodes.
const CAPACITY: usize = 23 + 4;
const WORKING_SLOTS: usize = 6 * CAPACITY;

// These roots have independent lifetimes, including one retained while the
// primary tree expands. Give each a distinct one-shot slot after all paths.
enum StandaloneRoot {
    Unused,
    FirstDeck,
    SecondDeck,
    RetainedDeck,
    CloseBeforeInstall,
}
const TABLE_SLOTS: usize = WORKING_SLOTS + StandaloneRoot::CloseBeforeInstall as usize + 1;
const ALLOCATION_CAPACITY: usize = 3 * CAPACITY + 9;
const FORMAT: Format = Format::Sv39;
const ALIAS: u64 = 0xffff_ffc0_0000_0000;

unsafe extern "C" {
    static limen_test_text_start: u8;
    static limen_test_read_only: u8;
    static limen_test_writable: u8;
}

#[repr(C, align(4096))]
struct Witness([u64; 512]);

static WITNESS: Witness = Witness([0x51ab_0dcd_1234_abcd; 512]);
static REPLACEMENT: Witness = Witness([0x8c11_772e_3210_6543; 512]);
static mut WRITABLE: u64 = 0x1234;
static QUALIFICATION: mapping::Qualification = mapping::Qualification::new();
static PROCESSOR_SOURCE: limen_server::cross::custody::internal::Source =
    limen_server::cross::custody::internal::Source::new(&QUALIFICATION);
static PEER_SOURCE: limen_server::cross::custody::internal::Source =
    limen_server::cross::custody::internal::Source::new(&QUALIFICATION);
static mut NEST: MaybeUninit<NestStorage> = MaybeUninit::uninit();
static ADMIN: HoldingSlot<mapping::DeckPermit> = HoldingSlot::new();
static INSPECT: HoldingSlot<mapping::DeckPermit> = HoldingSlot::new();
static SUCCESSOR_ADMIN: HoldingSlot<mapping::DeckPermit> = HoldingSlot::new();
static LAST_ADMIN: HoldingSlot<mapping::DeckPermit> = HoldingSlot::new();
const SHARE_MEMBERS: usize = 2;
// This fixture pays for three real secondary harts besides the Major.
const SHARE_PEERS: usize = 3;
const SHARE_ASSOCIATIONS: usize = SHARE_PEERS + 1;
static mut MEMBERS: mapping::MemberStorage<SHARE_MEMBERS> = mapping::MemberStorage::new();
static mut DECKS: DeckStorage<3> = DeckStorage::new();
static mut SPANS: SpanStorage<1> = SpanStorage::new();
static mut MEMOS: MemoStorage<1> = MemoStorage::new();
const SHARE_VIEWS: usize = 3;
const SHARE_TURNS: usize = PreparedSharedOffer::<SHARE_VIEWS, SHARE_MEMBERS>::turn_bound().unwrap();
static mut VIEWS: ViewStorage<SHARE_VIEWS> = ViewStorage::new();
static SHARE_RECEIVER: HoldingSlot<NestReserve> = HoldingSlot::new();
static TRANSFER_RECEIVER: HoldingSlot<NestReserve> = HoldingSlot::new();
type RecordPool = Pool<'static, Stable<Pend<NestReserve>>>;
static mut PEND_GROUPS: [GroupSlot<'static, Stable<Pend<NestReserve>>>; 1] = [GroupSlot::EMPTY];
static mut PEND_POOL: MaybeUninit<RecordPool> = MaybeUninit::uninit();
type EdgePool = Pool<'static, EdgeMaterial>;
static mut EDGE_GROUPS: [GroupSlot<'static, EdgeMaterial>; 1] = [GroupSlot::EMPTY];
static mut EDGE_POOL: MaybeUninit<EdgePool> = MaybeUninit::uninit();
static mut PEND_SUPPLY: MaybeUninit<PendPool<NestReserve>> = MaybeUninit::uninit();
static POOLED_RECEIVER: HoldingSlot<NestReserve> = HoldingSlot::new();
static EXTRA_SPACE: CageStorage = CageStorage::new();
static RESERVE_SPACE: CageStorage = CageStorage::new();
static PEER_SPACE: CageStorage = CageStorage::new();
static SPENDING: InitialSpend = InitialSpend::for_page_tables();
static CONSTRUCTION: [AllocationConstruction; TABLE_SLOTS] =
    [const { AllocationConstruction::new() }; TABLE_SLOTS];
static CELLS: [CellStorage; TABLE_SLOTS] = [const { CellStorage::for_table() }; TABLE_SLOTS];
static mut BRANCHES: [[TableBranch; CAPACITY]; TABLE_SLOTS] =
    [const { [const { TableBranch::EMPTY }; CAPACITY] }; TABLE_SLOTS];
static mut TABLES: [MaybeUninit<TableStore>; TABLE_SLOTS] =
    [const { MaybeUninit::uninit() }; TABLE_SLOTS];

#[derive(Clone, Copy)]
struct Node {
    level: usize,
    prefix: u64,
    store: &'static TableStore,
    id: TableId,
    allocation: AllocationId,
}

struct Tree<'a> {
    first_slot: usize,
    allowance: &'a Allowance,
    handle: Handle,
    nodes: [Option<Node>; CAPACITY],
    count: usize,
}

impl Tree<'_> {
    fn prefix(level: usize, address: u64) -> u64 {
        if level == FORMAT.levels() - 1 {
            0
        } else {
            address >> (12 + 9 * (level + 1))
        }
    }

    fn find(&self, level: usize, address: u64) -> Option<Node> {
        self.nodes
            .iter()
            .flatten()
            .copied()
            .find(|node| node.level == level && node.prefix == Self::prefix(level, address))
    }

    fn node(&mut self, level: usize, address: u64) -> Node {
        if let Some(node) = self.find(level, address) {
            return node;
        }
        assert!(self.count < self.nodes.len(), "prepaid tree path slots");
        let node = self.allocate_node(self.first_slot + self.count, level, address);
        self.nodes[self.count] = Some(node);
        self.count += 1;
        node
    }

    fn table_page(
        &self,
        slot: usize,
        construction: &'static AllocationConstruction,
    ) -> MappedStorage<'static> {
        let physical = BASE + (BACKING + slot) as u64 * PAGE;
        let range = extent(physical, physical + PAGE);
        let request = Request::new(
            ByteLength::new(PAGE),
            Alignment::new(PAGE).unwrap(),
            range,
            None,
            RamPurpose::PageTable,
        )
        .unwrap();
        let mut observations = [LookupObservation::EMPTY; 1];
        let mut lookup = self
            .allowance
            .source()
            .lookup(request, None, &mut observations)
            .unwrap();
        let candidate = loop {
            match lookup.step().unwrap() {
                Search::Candidate(value) => break value,
                Search::Pending => {}
                Search::NoRange => panic!("prepaid owned table page"),
            }
        };
        assert_eq!(candidate.physical(), range);
        let allocation = self.handle.reserve(candidate, construction, Fast).unwrap();
        assert_eq!(self.handle.issue(construction, Fast), Ok(allocation));
        let mut receiver = None;
        // This nonreturning test fixture is the original receiving owner
        // until the stable table accepts the actual allocation.
        unsafe { construction.take(&mut receiver) }.unwrap();
        unsafe { MappedStorage::prepare(receiver.take().unwrap(), mapped(range)) }
            .ok()
            .unwrap()
    }

    fn allocate_node(&self, slot: usize, level: usize, address: u64) -> Node {
        let material = self.table_page(slot, &CONSTRUCTION[slot]);
        let allocation = material.id();
        // Each slot is constructed once. Never borrow the enclosing arrays
        // again after publishing shared references to earlier elements.
        let table = unsafe {
            &mut *(&raw mut TABLES)
                .cast::<MaybeUninit<TableStore>>()
                .add(slot)
        };
        let branches = unsafe {
            &mut *(&raw mut BRANCHES)
                .cast::<[TableBranch; CAPACITY]>()
                .add(slot)
        };
        let links = if level == 0 {
            &mut branches[..0]
        } else {
            &mut branches[..]
        };
        let store = table.write(
            TableStore::for_level(metal_riscv64::mmu::format::internal(FORMAT), level, links)
                .unwrap(),
        );
        let id = publish_table_cell(store, &CELLS[slot], self.handle, material, Fast)
            .ok()
            .unwrap();
        store.prepare(id, Fast).unwrap();
        store.accept(id, Fast).unwrap();
        store.initialize(id, Fast).unwrap();
        assert_eq!(store.locate(allocation), Ok(Some(id)));
        Node {
            level,
            prefix: Self::prefix(level, address),
            store,
            id,
            allocation,
        }
    }

    fn map(&mut self, address: u64, physical: PhysicalAddress, access: LeafAccess) {
        let leaf = self.node(0, address);
        self.node(1, address);
        self.node(2, address);
        let index = FORMAT.index(InternalAddress::new(address), 0).unwrap();
        // The guest owns the exact fixed-image, retained description or
        // qualified RAM extent that this particular leaf is allowed to reach.
        unsafe {
            map_leaf(
                leaf.store,
                leaf.id,
                index,
                physical,
                access,
                Memory::Normal,
                Fast,
            )
        }
        .unwrap();
        assert_eq!(
            read_private(leaf.store, leaf.id, index, Fast).unwrap(),
            FORMAT.leaf(physical, 0, access).unwrap()
        );
    }

    fn identity(&mut self, range: PhysicalRange, access: LeafAccess) {
        assert!(range.start().get().is_multiple_of(PAGE));
        assert!(range.end().get().is_multiple_of(PAGE));
        for address in (range.start().get()..range.end().get()).step_by(PAGE as usize) {
            self.map(address, PhysicalAddress::new(address), access);
        }
    }

    fn parent(&self, child: Node) -> (Node, usize) {
        let address = child.prefix << (12 + 9 * (child.level + 1));
        let parent = self
            .find(child.level + 1, address)
            .expect("original prepared parent");
        let index = FORMAT
            .index(InternalAddress::new(address), parent.level)
            .unwrap();
        (parent, index)
    }

    fn link(&self) {
        for level in 0..FORMAT.levels() - 1 {
            for child in self
                .nodes
                .iter()
                .flatten()
                .copied()
                .filter(|node| node.level == level)
            {
                let (parent, index) = self.parent(child);
                parent
                    .store
                    .link_child(parent.id, index, child.store, child.id, Fast)
                    .unwrap();
            }
        }
    }
}

#[inline(never)]
fn prepare_working_tree(
    tree: &mut Tree<'_>,
    boot: &Boot<'_>,
    range: PhysicalRange,
    control: Option<device::Controls<'_>>,
    witness: &'static Witness,
) -> Node {
    prepare_tree(tree, boot, range, control, witness, |tree, writable| {
        if crate::HIGH_PEER_STACK {
            peer_unit::map_high_stack(tree, writable);
        } else {
            tree.identity(writable, LeafAccess::ReadWrite);
        }
    })
}

#[inline(never)]
fn prepare_tree(
    tree: &mut Tree<'_>,
    boot: &Boot<'_>,
    range: PhysicalRange,
    control: Option<device::Controls<'_>>,
    witness: &'static Witness,
    map_writable: impl FnOnce(&mut Tree<'_>, PhysicalRange),
) -> Node {
    let image = boot.image();
    let text = (&raw const limen_test_text_start).addr() as u64;
    let read_only = (&raw const limen_test_read_only).addr() as u64;
    let writable = (&raw const limen_test_writable).addr() as u64;
    assert_eq!(text, image.start().get());
    assert!(text < read_only && read_only < writable && writable < image.end().get());
    tree.identity(extent(text, read_only), LeafAccess::ReadExecute);
    tree.identity(extent(read_only, writable), LeafAccess::ReadOnly);
    map_writable(tree, extent(writable, image.end().get()));
    tree.identity(range, LeafAccess::ReadWrite);
    for base in [
        PEND_BASE,
        CELL_PEND_BASE,
        FLAT_PEND_BASE,
        EDGE_BASE,
        MANAGEMENT_BASE,
        DECK_BASE,
        CONTROL_BASE,
        PUSH_BASE,
        PULL_BASE,
        ROUTE_BASE,
        SUBMISSION_BASE,
        SIGN_BASE,
        ROLE_BASE,
        COPY_BASE,
        SEGMENT_BASE,
        SELECT_BASE,
        READ_BASE,
    ] {
        tree.identity(extent(base, base + 2 * PAGE), LeafAccess::ReadWrite);
    }

    // The original firmware description stays readable through the switch.
    // Its whole pages belong to the retained, independently described RAM.
    let dtb = boot.device_tree().expect("retained DTB");
    let first = PhysicalAddress::new(dtb.start as u64).align_down(Alignment::new(PAGE).unwrap());
    let end = PhysicalAddress::new(dtb.end as u64)
        .align_up(Alignment::new(PAGE).unwrap())
        .unwrap();
    let retained = PhysicalRange::new(first, end).unwrap();
    assert!(
        boot.dtb_memory()
            .unwrap()
            .ram()
            .any(|ram| ram.covers(retained))
    );
    assert!(!image.overlaps(retained) && !range.overlaps(retained));
    tree.identity(retained, LeafAccess::ReadOnly);

    let witness = ptr::from_ref(witness).addr() as u64;
    assert!(extent(read_only, writable).covers(extent(witness, witness + PAGE)));
    tree.map(ALIAS, PhysicalAddress::new(witness), LeafAccess::ReadOnly);
    if let Some(control) = control {
        device::map_registers(tree, control.controller);
        device::map_registers(tree, control.config);
        device::map_registers(tree, control.bar);
        device::map_registers(tree, control.peer_config);
        device::map_registers(tree, control.peer_bar);
    }
    tree.link();
    tree.find(2, text).unwrap()
}

#[inline(never)]
fn check_leaf(active: &mut Usage<'_, '_, CellPage>, witness: u64, read_only: u64, writable: u64) {
    // Retain the actual live leaf slot, not a second private byte borrow.
    use metal::memory::mmu::{internal::TranslationPhase, treaty::SwitchError};
    let address = InternalAddress::new(ALIAS + PAGE);
    let target = PhysicalAddress::new(witness);
    let mut edit = active
        .prepare_translation(
            address,
            target,
            ByteLength::new(PAGE),
            LeafAccess::ReadOnly,
            Fast,
        )
        .unwrap();
    assert_eq!(edit.phase(), TranslationPhase::Prepared);
    assert!(matches!(
        active.prepare_translation(
            address,
            target,
            ByteLength::new(PAGE),
            LeafAccess::ReadOnly,
            Fast
        ),
        Err(limen_server::basis::material::table::TableError::Occupied)
    ));
    assert_eq!(unsafe { active.restore() }, Err(SwitchError::Current));
    unsafe { active.install_translation(&mut edit, Fast) }.unwrap();
    assert_eq!(edit.phase(), TranslationPhase::Active);
    let value: u64;
    unsafe {
        asm!("ld {}, 0({})", out(reg) value, in(reg) address.get(), options(nostack, readonly))
    };
    assert_eq!(value, WITNESS.0[0]);
    unsafe { active.remove_translation(&mut edit, Fast) }.unwrap();
    assert_eq!(edit.phase(), TranslationPhase::Removed);
    let replacement_physical = ptr::from_ref(&REPLACEMENT).addr() as u64;
    assert!(
        extent(read_only, writable)
            .covers(extent(replacement_physical, replacement_physical + PAGE))
    );
    assert_ne!(replacement_physical, witness);
    let mut replacement = active
        .prepare_translation(
            address,
            PhysicalAddress::new(replacement_physical),
            ByteLength::new(PAGE),
            LeafAccess::ReadOnly,
            Fast,
        )
        .unwrap();
    // Repeated retirement of the original cannot cancel the replacement.
    unsafe { active.remove_translation(&mut edit, Fast) }.unwrap();
    unsafe { active.install_translation(&mut replacement, Fast) }.unwrap();
    let value: u64;
    unsafe {
        asm!("ld {}, 0({})", out(reg) value, in(reg) address.get(), options(nostack, readonly))
    };
    assert_eq!(value, REPLACEMENT.0[0]);
    unsafe { active.remove_translation(&mut replacement, Fast) }.unwrap();
    let mut cancelled = active
        .prepare_translation(
            address,
            target,
            ByteLength::new(PAGE),
            LeafAccess::ReadOnly,
            Fast,
        )
        .unwrap();
    unsafe { active.remove_translation(&mut cancelled, Fast) }.unwrap();
    assert_eq!(cancelled.phase(), TranslationPhase::Removed);
}

#[inline(never)]
fn check_retained_root<'control, 'scope>(
    tree: &Tree<'_>,
    root: Node,
    control: &'control mut metal::memory::mmu::treaty::LocalContext<'scope>,
    boot: &Boot<'_>,
) -> Usage<'control, 'scope, CellPage> {
    let charged = tree.allowance.balance().unwrap();
    let physical = root.store.material(root.id).unwrap().1.start();
    // Two independently frozen roots; the second will be retired while
    // the first is between confirmed local uses.
    let retained_root = unsafe { QualifiedRoot::prepare(root.store, root.id, Fast) }.unwrap();
    let (unused, unused_root) = retained_node(tree, StandaloneRoot::Unused);
    assert!(unsafe { QualifiedRoot::prepare(root.store, root.id, Fast) }.is_err());

    let mut active = unsafe { retained_root.bind(control, Fast) }.ok().unwrap();
    let mut retired = None;
    assert_eq!(
        unsafe { root.store.retire_private(root.id, &mut retired, Fast) },
        Err(TableError::State)
    );
    assert!(retired.is_none());
    metal::boot::treaty::write("BEGIN native root installation\n");
    unsafe { active.install() }.unwrap();
    assert_eq!(Context::current(), Context::paged(FORMAT, physical));
    let (mut active, error) = active
        .detach(Fast)
        .err()
        .expect("installed use stays with original hart");
    assert_eq!(error, TableError::State);
    unsafe { active.restore() }.unwrap();
    assert_eq!(Context::current(), Some(Context::BARE));
    let detached = active.detach(Fast).ok().unwrap();
    assert_eq!(detached.id(), root.id);
    assert_eq!(control.current().unwrap().root(), None);

    // There is no installation of the original root on either hart. An
    // unrelated complete refund cannot spend its actual reserved pages.
    let mut unused_retirement = unused_root.begin_retirement(Fast).ok().unwrap();
    use metal::memory::mmu::table::TableProgress;
    assert!((0..8).any(|_| unused_retirement.advance(Fast).unwrap() == TableProgress::Complete));
    assert_eq!(unused_retirement.advance(Fast), Ok(TableProgress::Complete));
    assert_eq!(unused.store.locate(unused.allocation), Ok(None));
    assert_eq!(tree.allowance.balance(), Ok(charged));
    for node in tree.nodes.iter().flatten() {
        assert_eq!(node.store.locate(node.allocation), Ok(Some(node.id)));
    }
    assert_eq!(Context::current(), Some(Context::BARE));

    let detached = smp::use_retained_root(detached, physical, boot.device_tree().unwrap());
    assert_eq!(detached.id(), root.id);
    assert_eq!(control.current().unwrap().root(), None);
    assert_eq!(tree.allowance.balance(), Ok(charged));
    let mut active = unsafe { detached.bind(control, Fast) }.ok().unwrap();
    unsafe { active.install() }.unwrap();
    assert_eq!(Context::current(), Context::paged(FORMAT, physical));
    metal::boot::treaty::write(
        "PASS retained-root harts=2 withdrawn=2 zero-resident=1 independent-refund=1 same-root=1 live-detach-denied=1\n",
    );
    active
}

#[inline(never)]
fn retained_node(tree: &Tree<'_>, slot: StandaloneRoot) -> (Node, QualifiedRoot<CellPage>) {
    let node = tree.allocate_node(WORKING_SLOTS + slot as usize, FORMAT.levels() - 1, 0);
    let root = unsafe { QualifiedRoot::prepare(node.store, node.id, Fast) }.unwrap();
    (node, root)
}

#[inline(never)]
fn check_decks(
    nest: &NestStorage,
    owner: &mut Custody<'_, '_>,
    tree: &Tree<'_>,
    format: device::Sv39,
    deck_supply: &'static PendPool<mapping::DeckPermit>,
) {
    let balance = tree.allowance.balance().unwrap();
    let primary = owner.deck();
    let primary_view = nest.observe_deck(primary).unwrap();
    let (first, root) = retained_node(tree, StandaloneRoot::FirstDeck);
    let (mut first_custody, admin, revoker) = owner
        .create_deck(
            root,
            {
                static CLOSE: DeckClose = DeckClose::new();
                DeckPublication::new(RootSupply::new(deck_supply, &ADMIN), &CLOSE)
            },
            Fast,
        )
        .ok()
        .unwrap();
    let id = first_custody.deck();
    assert_ne!(id, primary);
    assert_eq!(id.nest(), primary.nest());
    assert_eq!(first_custody.observe_deck(id).unwrap().root, Some(first.id));
    assert_eq!(
        first_custody.advance_retirement(),
        Err(mapping::Error::State)
    );
    static FILL: HoldingSlot<mapping::DeckPermit> = HoldingSlot::new();
    let (other_root, _) = external_view::empty_path(tree, format, 6);
    let (mut other_custody, other_admin, _) = unsafe {
        external::attach_owned_provided(
            owner,
            other_root,
            {
                static mut ROOT_SLOT: external::RootSlot<
                    limen_server::basis::material::table::CellPage,
                    metal_riscv64::mmu::iommu::Controller<'static>,
                > = external::RootSlot::new();
                &mut *(&raw mut ROOT_SLOT)
            },
            {
                static CLOSE: DeckClose = DeckClose::new();
                DeckPublication::new(RootSupply::new(deck_supply, &FILL), &CLOSE)
            },
            mapping::DeckRights::new(&[
                mapping::DeckOperation::Inspect,
                mapping::DeckOperation::Shut,
            ])
            .unwrap(),
            Fast,
        )
    }
    .ok()
    .unwrap();
    let other = other_custody.deck();
    let device = device::Fixture::prepare(tree, format);
    let device = device.reject_full(owner, deck_supply);
    let (second, root) = retained_node(tree, StandaloneRoot::SecondDeck);
    let (root, error) = owner
        .create_deck(
            root,
            {
                static CLOSE: DeckClose = DeckClose::new();
                DeckPublication::new(RootSupply::new(deck_supply, &SUCCESSOR_ADMIN), &CLOSE)
            },
            Fast,
        )
        .err()
        .unwrap();
    assert_eq!(error, mapping::Error::Capacity);
    assert_eq!(root.id(), second.id);
    let (inspect, _) = owner
        .nest()
        .locate(owner.id())
        .derive_deck(
            admin,
            deck_supply,
            &INSPECT,
            mapping::DeckRights::only(mapping::DeckOperation::Inspect),
            Fast,
        )
        .unwrap();
    assert!(matches!(
        owner.nest().locate(owner.id()).derive_deck(
            inspect,
            deck_supply,
            &LAST_ADMIN,
            const {
                mapping::DeckRights::new(&[
                    mapping::DeckOperation::Inspect,
                    mapping::DeckOperation::Shut,
                ])
                .expect("valid Context rights")
            },
            Fast
        ),
        Err(mapping::Error::Scope)
    ));
    assert_eq!(nest.inspect_deck(inspect, Fast), nest.observe_deck(id));
    assert_eq!(
        nest.close_deck_authorized(inspect, Fast),
        Err(mapping::Error::Scope)
    );
    // Closing an unclaimed offer recovers the exact original tree locally.
    first_custody.offer(smp::peer(), &PEER_SOURCE).unwrap();
    assert_eq!(first_custody.observe_deck(id).unwrap().root, Some(first.id));
    nest.close_deck_authorized(admin, Fast).unwrap();
    assert_eq!(
        first_custody.observe_deck(id).unwrap().phase,
        mapping::Phase::Closing
    );
    revoker.revoke().unwrap();
    assert_eq!(
        nest.inspect_deck(inspect, Fast),
        Err(mapping::Error::Pend(pend::Error::Revoked))
    );
    assert_eq!(first_custody.advance_retirement(), Ok(Progress::Pending));
    owner.nest().close_deck(id).unwrap();
    assert_eq!(
        nest.observe_deck(id).unwrap().phase,
        mapping::Phase::Draining
    );
    for _ in 0..16 {
        if first_custody.advance_retirement().unwrap() == Progress::Retired {
            break;
        }
    }
    assert_eq!(nest.observe_deck(id), Err(mapping::Error::Gone));
    assert_eq!(first_custody.observe_deck(id), Err(mapping::Error::Gone));
    assert_eq!(first.store.locate(first.allocation), Ok(None));
    let (root, failure) = owner
        .create_deck(
            root,
            {
                static CLOSE: DeckClose = DeckClose::new();
                DeckPublication::new(RootSupply::new(deck_supply, &ADMIN), &CLOSE)
            },
            Fast,
        )
        .err()
        .unwrap();
    assert!(matches!(failure, mapping::Error::Pend(_)));
    assert_eq!(root.id(), second.id);
    inspect.release().unwrap();
    admin.release().unwrap();
    deck_authority::settle(nest, owner.id(), deck_supply);
    let old_device = device.check(nest, owner, tree, deck_supply);
    let (mut next_custody, next_admin, _) = owner
        .create_projectable_deck(
            root,
            {
                static CLOSE: DeckClose = DeckClose::new();
                DeckPublication::new(RootSupply::new(deck_supply, &SUCCESSOR_ADMIN), &CLOSE)
            },
            Fast,
        )
        .ok()
        .unwrap();
    let next = next_custody.deck();
    assert!(matches!(
        owner.nest().locate(owner.id()).derive_deck(
            next_admin,
            deck_supply,
            &LAST_ADMIN,
            mapping::DeckRights::only(mapping::DeckOperation::Protect),
            Fast
        ),
        Err(mapping::Error::Scope)
    ));
    assert_ne!(id, next);
    assert_eq!(
        owner.nest().close_deck(old_device),
        Err(mapping::Error::Gone)
    );
    assert_eq!(owner.nest().close_deck(id), Err(mapping::Error::Gone));
    assert_eq!(
        next_custody.observe_deck(next).unwrap().root,
        Some(second.id)
    );
    nest.close_deck_authorized(next_admin, Fast).unwrap();
    for _ in 0..16 {
        if next_custody.advance_retirement().unwrap() == Progress::Retired {
            break;
        }
    }
    assert_eq!(nest.observe_deck(next), Err(mapping::Error::Gone));
    assert_eq!(
        nest.inspect_deck(next_admin, Fast),
        Err(mapping::Error::Gone)
    );
    next_admin.release().unwrap();
    owner.nest().close_deck(other).unwrap();
    for _ in 0..64 {
        if other_custody.advance_deck_retirement(other, Fast).unwrap() == Progress::Retired {
            break;
        }
    }
    assert_eq!(nest.observe_deck(other), Err(mapping::Error::Gone));
    other_admin.release().unwrap();
    deck_authority::settle(nest, owner.id(), deck_supply);
    assert_eq!(tree.allowance.balance(), Ok(balance));
    assert_eq!(nest.observe_deck(primary), Ok(primary_view));
    metal::boot::treaty::write(
        "PASS nest-context retained=2 capacity-return=1 reused=1 stale=1 independent-refund=1 derive=1 revoke=1\n",
    );
}

#[inline(never)]
fn check_private_image(
    owner: &mut Custody<'_, '_>,
    tree: &Tree<'_>,
    other: &Tree<'_>,
    peer: mapping::DeckId,
    peer_root: PhysicalAddress,
    supply: &'static PendPool<CellPermit>,
) {
    use limen_server::basis::material::grip;
    static IMAGE: mapping_tests::image::Image = mapping_tests::image::Image::new();
    static mut ACCESSES: grip::Pool<2> = grip::Pool::new();
    static mut SLOT: MaybeUninit<CellStorage> = MaybeUninit::uninit();
    let slot = unsafe {
        (&mut *(&raw mut SLOT)).write(CellStorage::for_general(&mut *(&raw mut ACCESSES)).unwrap())
    };
    let address = ALIAS + PAGE;
    let table = tree.find(0, address).unwrap();
    let other_leaf = other.find(0, address).unwrap();
    let start = BASE + (PAGES as u64 - 1) * PAGE;
    assert!(start >= BASE + (BACKING + TABLE_SLOTS) as u64 * PAGE);
    unsafe {
        mapping_tests::image::check(
            &IMAGE,
            owner,
            tree.allowance,
            extent(start, start + PAGE),
            mapped,
            slot,
            address,
            (table.store, table.id),
            supply,
            |run| {
                assert_eq!(
                    mapping_tests::descriptor((other_leaf.store, other_leaf.id), address),
                    0
                );
                smp::check_private_fetch(peer, peer_root, address);
                assert_eq!(run(), 37);
            },
        );
    }
    metal::boot::treaty::write(
        "PASS nest-private-rx contexts=2 harts=2 primary-fetch=1 peer-unmapped=1 peer-fetch-fault=1 primary-still-executable=1 primary-reauthorized=1 original-refund=1\n",
    );
}

fn check_processor_context(
    nest: &'static NestStorage,
    owner: &mut Custody<'_, '_>,
    primary: &Tree<'_>,
    boot: &Boot<'_>,
    range: PhysicalRange,
    bootstrap: limen_server::basis::pend::HoldingAccess<mapping::DeckPermit>,
    supply: &'static PendPool<CellPermit>,
    flat_supply: &'static PendPool<FlatPermit>,
    reserve_supply: &'static PendPool<NestReserve>,
    deck_supply: &'static PendPool<mapping::DeckPermit>,
    service_supplies: ServiceSupplies,
    delivery_supplies: (
        &'static PendPool<mapping::delivery::Push>,
        &'static PendPool<mapping::delivery::Pull>,
    ),
) -> limen_server::basis::pend::HoldingAccess<mapping::DeckPermit> {
    static PAGER: HoldingSlot<mapping::DeckPermit> = HoldingSlot::new();
    let pager = owner
        .nest()
        .locate(owner.id())
        .derive_deck(
            bootstrap,
            deck_supply,
            &PAGER,
            const {
                mapping::DeckRights::new(&[
                    mapping::DeckOperation::Project,
                    mapping::DeckOperation::Recover,
                ])
                .expect("valid Context rights")
            },
            Fast,
        )
        .unwrap()
        .0;
    shared::check(
        owner,
        primary,
        boot,
        range,
        bootstrap,
        supply,
        flat_supply,
        reserve_supply,
        service_supplies,
    );
    static ADMIN: HoldingSlot<mapping::DeckPermit> = HoldingSlot::new();
    static PROJECT: HoldingSlot<mapping::DeckPermit> = HoldingSlot::new();
    static BIND: HoldingSlot<mapping::DeckPermit> = HoldingSlot::new();
    static INSPECT: HoldingSlot<mapping::DeckPermit> = HoldingSlot::new();
    static CLOSED: HoldingSlot<mapping::DeckPermit> = HoldingSlot::new();
    static CHILD: HoldingSlot<mapping::DeckPermit> = HoldingSlot::new();
    let before = primary.allowance.balance().unwrap();
    let mut peer = Tree {
        first_slot: CAPACITY,
        allowance: primary.allowance,
        handle: primary.handle,
        nodes: [None; CAPACITY],
        count: 0,
    };
    let node = prepare_tree(&mut peer, boot, range, None, &WITNESS, |tree, writable| {
        tree.identity(writable, LeafAccess::ReadWrite);
        // The User recovery witness runs on this original independent
        // root after all other native users of the image stack returned.
        user::map(tree);
    });
    let address = node.store.material(node.id).unwrap().1.start();
    let root = unsafe { QualifiedRoot::prepare(node.store, node.id, Fast) }.unwrap();
    let (root, failure) = owner
        .create_managed_deck(
            root,
            {
                static CLOSE: DeckClose = DeckClose::new();
                DeckPublication::new(RootSupply::new(deck_supply, &ADMIN), &CLOSE)
            },
            mapping::DeckRights::only(mapping::DeckOperation::Unproject),
            Fast,
        )
        .err()
        .unwrap();
    assert_eq!(failure, mapping::Error::Scope);
    assert_eq!(root.id(), node.id);
    let (mut peer_custody, admin, _) = owner
        .create_managed_deck(
            root,
            {
                static CLOSE: DeckClose = DeckClose::new();
                DeckPublication::new(RootSupply::new(deck_supply, &ADMIN), &CLOSE)
            },
            const {
                mapping::DeckRights::new(&[
                    mapping::DeckOperation::Inspect,
                    mapping::DeckOperation::Shut,
                    mapping::DeckOperation::AdmitUnit,
                    mapping::DeckOperation::Project,
                    mapping::DeckOperation::Protect,
                    mapping::DeckOperation::Unproject,
                    mapping::DeckOperation::Recover,
                ])
                .expect("valid Context rights")
            },
            Fast,
        )
        .ok()
        .unwrap();
    let id = peer_custody.deck();
    static EDITS: HoldingSlot<mapping::DeckPermit> = HoldingSlot::new();
    let (edits, _) = owner
        .nest()
        .locate(owner.id())
        .derive_deck(
            admin,
            deck_supply,
            &EDITS,
            const {
                mapping::DeckRights::new(&[
                    mapping::DeckOperation::Inspect,
                    mapping::DeckOperation::Shut,
                    mapping::DeckOperation::AdmitUnit,
                    mapping::DeckOperation::Project,
                    mapping::DeckOperation::Protect,
                    mapping::DeckOperation::Unproject,
                    mapping::DeckOperation::Recover,
                ])
                .expect("valid Context rights")
            },
            Fast,
        )
        .unwrap();
    let (bind, revoke) = owner
        .nest()
        .locate(owner.id())
        .derive_deck(
            admin,
            deck_supply,
            &BIND,
            mapping::DeckRights::only(mapping::DeckOperation::AdmitUnit),
            Fast,
        )
        .unwrap();
    let (inspect, _) = owner
        .nest()
        .locate(owner.id())
        .derive_deck(
            edits,
            deck_supply,
            &INSPECT,
            const {
                mapping::DeckRights::new(&[
                    mapping::DeckOperation::Inspect,
                    mapping::DeckOperation::Shut,
                ])
                .expect("valid Context rights")
            },
            Fast,
        )
        .unwrap();
    assert!(matches!(
        owner.nest().locate(owner.id()).derive_deck(
            inspect,
            deck_supply,
            &CHILD,
            mapping::DeckRights::only(mapping::DeckOperation::AdmitUnit),
            Fast
        ),
        Err(mapping::Error::Scope)
    ));
    let (closing, ancestor) = owner
        .nest()
        .locate(owner.id())
        .derive_deck(
            bind,
            deck_supply,
            &CLOSED,
            mapping::DeckRights::only(mapping::DeckOperation::AdmitUnit),
            Fast,
        )
        .unwrap();
    let (descendant, _) = owner
        .nest()
        .locate(owner.id())
        .derive_deck(
            closing,
            deck_supply,
            &CHILD,
            mapping::DeckRights::only(mapping::DeckOperation::AdmitUnit),
            Fast,
        )
        .unwrap();
    ancestor.revoke().unwrap();
    let processor = smp::peer();
    let current = Context::current();
    assert_ne!(current, Context::paged(FORMAT, address));
    peer_custody.offer(processor, &PEER_SOURCE).unwrap();
    assert_eq!(
        peer_custody.observe_use(),
        Ok(Some(Use::Offered(processor)))
    );
    assert_eq!(
        peer_custody.offer(processor, &PEER_SOURCE),
        Err(mapping::Error::Busy)
    );
    smp::start_deck(nest, id, boot.device_tree().unwrap(), address);
    shared_peers::check_bare(shared_peers::Step::DeckInstalled);
    assert_eq!(
        peer_custody.observe_use(),
        Ok(Some(Use::Installed(processor)))
    );
    assert_eq!(Context::current(), current);
    assert_eq!(
        unsafe { (ALIAS as *const u64).read_volatile() },
        WITNESS.0[0]
    );
    let window = InternalAddress::new(ALIAS + (2 << 30) - PAGE)
        .range(ByteLength::new(PAGE))
        .unwrap();
    smp::check_fault(id, bind);
    check_private_image(owner, primary, &peer, id, address, supply);
    let sender = other_deck::install(owner, nest, primary, boot, range, id, deck_supply);
    // Check the idle hart at both ends of the sender's actual residency.
    // Each bounded wait covers one phase of the handoff.
    shared_peers::advance(1, shared_peers::Step::SenderInstalled);
    let data_start = BASE + (PAGES as u64 - 2) * PAGE;
    unsafe {
        mapping_tests::flat_recoverable::check(
            owner,
            nest,
            pager,
            bootstrap,
            (id, edits),
            primary.allowance,
            extent(data_start, data_start + 2 * PAGE),
            extent(data_start - 4 * PAGE, data_start - PAGE),
            mapped,
            ALIAS + PAGE,
            &|at| (at as *const u64).read_volatile(),
            &|at, v| (at as *mut u64).write_volatile(v),
            supply,
            flat_supply,
            reserve_supply,
            deck_supply,
            delivery_supplies,
            service_supplies,
        );
    }
    sender.retire(nest);
    shared_peers::check_bare(shared_peers::Step::SenderRetired);
    deck_authority::settle(nest, owner.id(), deck_supply);
    let (project, project_revoker) = owner
        .nest()
        .locate(owner.id())
        .derive_deck(
            admin,
            deck_supply,
            &PROJECT,
            mapping::DeckRights::only(mapping::DeckOperation::Project),
            Fast,
        )
        .unwrap();
    internal_view::check(
        owner,
        primary,
        &peer,
        id,
        project,
        inspect,
        edits,
        project_revoker,
        bootstrap,
        supply,
        reserve_supply,
        deck_supply,
        |owner, additional, change, input| {
            smp::check_unit_commit(owner, window, id, reserve_supply);
            let unit = smp::start_ending_unit(smp::UnitGrants {
                id,
                other: owner.execution_binding(),
                bind,
                inspect,
                revoked: descendant,
            });
            revoke.revoke().unwrap();
            // Earlier two-User cases can return the two member slots in
            // either order. Check the complete supply and the exact Unit.
            let mut member = None;
            for slot in 0..SHARE_MEMBERS {
                if let Some(actual) = owner.nest().deck_member_at(id, slot).unwrap() {
                    assert_eq!(actual, unit);
                    assert!(member.replace(slot).is_none());
                }
                assert_eq!(owner.nest().deck_member_at(owner.deck(), slot), Ok(None));
            }
            let member = member.expect("missing original member during Ending");
            assert_eq!(nest.locate(owner.id()).observe().unwrap().seats, 1);
            let charged = primary.allowance.balance().unwrap();
            nest.close_deck_authorized(admin, Fast).unwrap();
            assert_eq!(peer_custody.advance_retirement(), Ok(Progress::Pending));
            assert_eq!(node.store.locate(node.allocation), Ok(Some(node.id)));
            assert_eq!(primary.allowance.balance(), Ok(charged));
            assert_eq!(
                nest.observe_deck(id).unwrap().phase,
                mapping::Phase::Closing
            );
            assert_eq!(nest.deck_view(id), Ok(Some(additional)));
            assert_eq!(nest.next_deck_view(id, Some(additional)), Ok(None));
            assert_eq!(
                nest.next_deck_view(owner.deck(), Some(additional)),
                Err(mapping::Error::Scope)
            );
            assert_eq!(
                owner.nest().observe_view(additional).unwrap().phase(),
                mapping::ViewPhase::Active
            );
            smp::finish_ending_unit();
            internal_view::reject_closed_deck(change, input);
            assert_eq!(owner.nest().deck_member_at(id, member), Ok(None));
            assert_eq!(nest.locate(owner.id()).observe().unwrap().seats, 0);
            smp::withdraw_deck(id);
            assert_eq!(peer_custody.observe_use(), Ok(Some(Use::Returned)));
        },
    );
    project.release().unwrap();
    edits.release().unwrap();
    for _ in 0..(CAPACITY * 8 + 4) {
        if peer_custody.advance_retirement().unwrap() == Progress::Retired {
            break;
        }
    }
    assert_eq!(nest.observe_deck(id), Err(mapping::Error::Gone));
    assert_eq!(Context::current(), current);
    for node in peer.nodes.iter().flatten() {
        assert_eq!(node.store.locate(node.allocation), Ok(None));
    }
    assert_eq!(primary.allowance.balance(), Ok(before));
    descendant.release().unwrap();
    closing.release().unwrap();
    inspect.release().unwrap();
    bind.release().unwrap();
    admin.release().unwrap();
    deck_authority::settle(nest, owner.id(), deck_supply);
    metal::boot::treaty::write(
        "PASS nest-cpu contexts=2 harts=2 concurrent-roots=1 delayed-refund=1 peer-withdrawn=1 primary-retained=1\n",
    );
    pager
}

#[inline(never)]
fn retain_other_deck(
    owner: &mut Custody<'_, '_>,
    tree: &Tree<'_>,
    deck_supply: &'static PendPool<mapping::DeckPermit>,
) -> (Node, RootCustody, pend::HoldingAccess<mapping::DeckPermit>) {
    let (last, root) = retained_node(tree, StandaloneRoot::RetainedDeck);
    let (last_deck, last_admin, _) = owner
        .create_deck(
            root,
            {
                static CLOSE: DeckClose = DeckClose::new();
                DeckPublication::new(RootSupply::new(deck_supply, &LAST_ADMIN), &CLOSE)
            },
            Fast,
        )
        .ok()
        .unwrap();
    (last, last_deck, last_admin)
}

#[inline(never)]
fn check_installation_close(
    nest: &'static NestStorage,
    owner: &mut Custody<'_, '_>,
    primary: &Tree<'_>,
    boot: &Boot<'_>,
    range: PhysicalRange,
    deck_supply: &'static PendPool<mapping::DeckPermit>,
) {
    static ADMIN: [HoldingSlot<mapping::DeckPermit>; 2] = [const { HoldingSlot::new() }; 2];
    static CLOSE: [DeckClose; 2] = [const { DeckClose::new() }; 2];
    let before = primary.allowance.balance().unwrap();
    for (index, claim_first) in [false, true].into_iter().enumerate() {
        let mut peer = Tree {
            first_slot: 3 * CAPACITY,
            allowance: primary.allowance,
            handle: primary.handle,
            nodes: [None; CAPACITY],
            count: 0,
        };
        let (node, root) = if claim_first {
            let node = prepare_working_tree(&mut peer, boot, range, None, &WITNESS);
            let root = unsafe { QualifiedRoot::prepare(node.store, node.id, Fast) }.unwrap();
            (node, root)
        } else {
            // Close wins before installation. This cold root needs no working
            // mappings, and its one-shot slot is outside the later live tree.
            retained_node(&peer, StandaloneRoot::CloseBeforeInstall)
        };
        let (mut custody, admin, _) = owner
            .create_deck(
                root,
                DeckPublication::new(RootSupply::new(deck_supply, &ADMIN[index]), &CLOSE[index]),
                Fast,
            )
            .ok()
            .unwrap();
        let id = custody.deck();
        custody.offer(smp::peer(), &PEER_SOURCE).unwrap();
        if claim_first {
            let physical = node.store.material(node.id).unwrap().1.start();
            let paid = primary.allowance.balance().unwrap();
            smp::claim_deck(nest, id);
            assert_eq!(custody.collect_returned(), Err(mapping::Error::Busy));
            let original = smp::install_claimed(id, physical);
            smp::release_claimed(id, physical);
            assert_eq!(
                custody.observe_use(),
                Ok(Some(Use::Withdrawing(smp::peer())))
            );
            assert_eq!(custody.collect_returned(), Err(mapping::Error::Busy));
            let successor = shared_peers::hart(boot, 0);
            assert_eq!(
                custody.offer(successor, &PEER_SOURCE),
                Err(mapping::Error::Busy)
            );
            assert_eq!(
                nest.inspect_deck(admin, Fast).unwrap().phase,
                mapping::Phase::Living
            );
            smp::withdraw_deck(id);
            custody.collect_returned().unwrap();
            let retained = custody.observe_deck(id).unwrap();
            assert_eq!(retained.phase, mapping::Phase::Living);
            assert_eq!(retained.root, Some(node.id));
            assert_eq!(custody.observe_use(), Ok(None));
            assert_eq!(primary.allowance.balance(), Ok(paid));
            assert_eq!(node.store.locate(node.allocation), Ok(Some(node.id)));
            custody.offer(successor, &PEER_SOURCE).unwrap();
            shared_peers::accept_deck(nest, id, physical, original);
            assert_eq!(custody.observe_use(), Ok(Some(Use::Installed(successor))));
            assert_eq!(
                nest.inspect_deck(admin, Fast).unwrap().phase,
                mapping::Phase::Living
            );
            shared_peers::advance(0, shared_peers::Step::ReturnDeck);
            custody.collect_returned().unwrap();
            assert_eq!(custody.observe_deck(id).unwrap().root, Some(node.id));
            assert_eq!(primary.allowance.balance(), Ok(paid));
            custody.offer(smp::peer(), &PEER_SOURCE).unwrap();
        }
        smp::close_installation(nest, id, admin, claim_first);
        assert_eq!(custody.observe_use(), Ok(Some(Use::Returned)));
        assert_eq!(custody.observe_deck(id).unwrap().root, Some(node.id));
        assert!(
            (0..(CAPACITY * 8 + 4))
                .any(|_| { custody.advance_retirement().unwrap() == Progress::Retired })
        );
        assert_eq!(nest.observe_deck(id), Err(mapping::Error::Gone));
        assert_eq!(node.store.locate(node.allocation), Ok(None));
        for node in peer.nodes.iter().flatten() {
            assert_eq!(node.store.locate(node.allocation), Ok(None));
        }
        admin.release().unwrap();
        deck_authority::settle(nest, owner.id(), deck_supply);
        assert_eq!(primary.allowance.balance(), Ok(before));
    }
    metal::boot::treaty::write(
        "PASS nest-install-claim close-first-no-install=1 claim-first-native-complete=1 closed-ready-denied=1 original-root-returned=2 original-refund=2\n",
    );
    metal::boot::treaty::write(
        "PASS nest-root-reassignment same-deck=1 open=1 same-root=1 pending-not-returned=1 other-hart=1 stale-binding=1 original-refund=1\n",
    );
}

#[inline(never)]
fn drain_last_deck(
    nest: &'static NestStorage,
    owner: &mut Custody<'_, '_>,
    tree: &Tree<'_>,
    boot: &Boot<'_>,
    other: (Node, RootCustody, pend::HoldingAccess<mapping::DeckPermit>),
    supply: &'static PendPool<CellPermit>,
    deck_supply: &'static PendPool<mapping::DeckPermit>,
) {
    let (last, mut last_custody, last_admin) = other;
    let last_deck = last_custody.deck();
    last_custody.offer(smp::peer(), &PEER_SOURCE).unwrap();
    smp::claim_deck(nest, last_deck);
    assert_eq!(
        last_custody.observe_use(),
        Ok(Some(Use::Starting(smp::peer())))
    );
    distinct::protect_during_close(owner, tree, boot, last_deck, supply);
    smp::withdraw_deck(last_deck);
    assert_eq!(last_custody.observe_use(), Ok(Some(Use::Returned)));
    metal::boot::treaty::write("PASS nest-cpu parent-close-before-install=1 resident-reused=1\n");
    // The parent's logical cursor discovers the child; its original custody
    // returns that tree before the primary installation is withdrawn.
    for _ in 0..18 {
        if nest.observe_deck(last_deck) == Err(mapping::Error::Gone) {
            break;
        }
        assert_eq!(
            nest.locate(owner.id()).advance_retirement(),
            Ok(Progress::Pending)
        );
        if nest.observe_deck(last_deck).unwrap().phase != mapping::Phase::Living {
            last_custody.advance_retirement().unwrap();
        }
    }
    assert_eq!(nest.observe_deck(last_deck), Err(mapping::Error::Gone));
    last_admin.release().unwrap();
    deck_authority::settle(nest, owner.id(), deck_supply);
    assert_eq!(last.store.locate(last.allocation), Ok(None));
    assert_eq!(unsafe { owner.advance_retirement() }, Ok(Progress::Pending));
}

pub fn check<const VIEW_ONLY: bool, const PAIRED: bool>(boot: &mut Boot<'_>) {
    if crate::ROOT_ROUND_TRIP {
        round_trip::check(boot);
        return;
    }
    if PAIRED {
        assert!(VIEW_ONLY);
    } else if crate::HIGH_PEER_STACK {
        assert!(VIEW_ONLY && crate::PEER_UNIT_SWITCH);
    } else {
        smp::start::<VIEW_ONLY>(boot);
    }
    if !VIEW_ONLY {
        smp::check_pool(boot);
    }
    metal::boot::treaty::write("BEGIN owned root construction\n");
    assert_eq!(Context::current(), Some(Context::BARE));
    let device_tree = boot.device_tree_description().unwrap();
    let device_registers = (!VIEW_ONLY).then(|| device::registers(&device_tree));
    let cpu = boot.riscv_cpus().cpu(boot.processor() as u64).unwrap();
    let mmu = RiscvMmu::describe(&cpu).unwrap().unwrap();
    assert!(matches!(mmu.maximum(), MaximumMode::Paged(mode) if mode >= FORMAT));
    let mut control = unsafe { admit_context(mmu) }.unwrap();

    let mut pend_material = None;
    let mut pend_budget = None;
    let mut pend_receipt = None;
    let (pend_pool, pend_group, pend_source) = unsafe {
        pool_material::install_at(
            boot,
            PEND_BASE,
            &mut *(&raw mut PEND_GROUPS),
            &mut pend_material,
            &mut pend_budget,
            &mut pend_receipt,
        )
    };
    let pend_pool = unsafe { (&mut *(&raw mut PEND_POOL)).write(pend_pool) };
    let mut edge_material = None;
    let mut edge_budget = None;
    let mut edge_receipt = None;
    let (edge_pool, edge_group, edge_source) = unsafe {
        pool_material::install_at(
            boot,
            EDGE_BASE,
            &mut *(&raw mut EDGE_GROUPS),
            &mut edge_material,
            &mut edge_budget,
            &mut edge_receipt,
        )
    };
    let edge_pool = unsafe { (&mut *(&raw mut EDGE_POOL)).write(edge_pool) };
    let pend_supply =
        unsafe { (&mut *(&raw mut PEND_SUPPLY)).write(PendPool::new(pend_pool, edge_pool)) };
    let pend_storage = pend_pool.supply(pend_group).unwrap();
    let cell_supply = cell_access::Supply::install(boot, edge_pool);
    let cell_pend = cell_supply.pend;
    static mut FLAT_RECORDS: record_supply::Storage<FlatPermit> = record_supply::Storage::new();
    static mut MANAGEMENT_RECORDS: record_supply::Storage<mapping::NestId> =
        record_supply::Storage::new();
    let flat_supply =
        unsafe { (&mut *(&raw mut FLAT_RECORDS)).install(boot, FLAT_PEND_BASE, edge_pool) };
    let flat_pend = flat_supply.pend;
    let management_supply =
        unsafe { (&mut *(&raw mut MANAGEMENT_RECORDS)).install(boot, MANAGEMENT_BASE, edge_pool) };
    let management_pend = management_supply.pend;
    static mut DECK_RECORDS: record_supply::Storage<mapping::DeckPermit> =
        record_supply::Storage::new();
    let deck_funding =
        unsafe { (&mut *(&raw mut DECK_RECORDS)).install(boot, DECK_BASE, edge_pool) };
    let deck_supply = deck_funding.pend;
    static mut CONTROL_RECORDS: record_supply::Storage<
        limen_server::basis::material::direct::Permit,
    > = record_supply::Storage::new();
    let control_funding =
        unsafe { (&mut *(&raw mut CONTROL_RECORDS)).install(boot, CONTROL_BASE, edge_pool) };
    let controls = control_funding.pend;
    static mut PUSH_RECORDS: record_supply::Storage<mapping::delivery::Push> =
        record_supply::Storage::new();
    static mut PULL_RECORDS: record_supply::Storage<mapping::delivery::Pull> =
        record_supply::Storage::new();
    let push_funding =
        unsafe { (&mut *(&raw mut PUSH_RECORDS)).install(boot, PUSH_BASE, edge_pool) };
    let pull_funding =
        unsafe { (&mut *(&raw mut PULL_RECORDS)).install(boot, PULL_BASE, edge_pool) };
    let delivery_supplies = (push_funding.pend, pull_funding.pend);
    static mut ROUTE_RECORDS: record_supply::Storage<RouteGrant> = record_supply::Storage::new();
    let route_funding =
        unsafe { (&mut *(&raw mut ROUTE_RECORDS)).install(boot, ROUTE_BASE, edge_pool) };
    static mut SUBMISSION_RECORDS: record_supply::Storage<UnitPermit> =
        record_supply::Storage::new();
    let submission_funding =
        unsafe { (&mut *(&raw mut SUBMISSION_RECORDS)).install(boot, SUBMISSION_BASE, edge_pool) };
    static mut COPY_RECORDS: record_supply::Storage<CopyPermit> = record_supply::Storage::new();
    let copy_funding =
        unsafe { (&mut *(&raw mut COPY_RECORDS)).install(boot, COPY_BASE, edge_pool) };
    // A routed User may need the original Route pair, two typed roles and
    // both products of a single Initial publication at the same time.
    static mut SEGMENT_GROUPS: [GroupSlot<'static, cage::Segment>; 1] = [GroupSlot::EMPTY];
    static mut SEGMENTS: MaybeUninit<Pool<'static, cage::Segment>> = MaybeUninit::uninit();
    let mut segment_budget = None;
    let mut segment_receipt = None;
    let (segments, segment_group, segment_source) = unsafe {
        pool_material::install_at(
            boot,
            SEGMENT_BASE,
            &mut *(&raw mut SEGMENT_GROUPS),
            &mut None,
            &mut segment_budget,
            &mut segment_receipt,
        )
    };
    let segments = unsafe { (&mut *(&raw mut SEGMENTS)).write(segments) };
    static mut ROLE_RECORDS: record_supply::Storage<RolePermit> = record_supply::Storage::new();
    let role_funding =
        unsafe { (&mut *(&raw mut ROLE_RECORDS)).install(boot, ROLE_BASE, edge_pool) };
    static mut SIGN_RECORDS: record_supply::Storage<SignPermit> = record_supply::Storage::new();
    let sign_funding =
        unsafe { (&mut *(&raw mut SIGN_RECORDS)).install(boot, SIGN_BASE, edge_pool) };

    let payload = unsafe { routed::payload::Grants::install(boot, edge_pool) };
    let range = extent(BASE, BASE + PAGES as u64 * PAGE);
    let evidence = retirement(boot, range);
    let mut storage = [None; 1];
    let mut regions = boot
        .regions(ByteLength::new(PAGE), Some(&evidence), &mut storage)
        .unwrap();
    assert!(regions.entries().map(|region| region.physical).eq([range]));
    let backing = extent(BASE, BASE + BACKING as u64 * PAGE);
    let mut allowance = None;
    let source = unsafe {
        regions.allocator(
            &mut Some(mapped(backing)),
            Config {
                granule: ByteLength::new(PAGE),
                maximum: range.length(),
                regions: 1,
                grains: PAGES,
                roots: 8,
                allocations: ALLOCATION_CAPACITY,
                returns: ALLOCATION_CAPACITY,
                allowances: 1,
                edits: 128,
            },
            ALLOCATION_CAPACITY as u64 * PAGE,
            &mut allowance,
            &mut [],
        )
    }
    .unwrap()
    .unwrap();
    let allowance = allowance.as_ref().unwrap();
    assert!(ptr::eq(source, allowance.source()));
    let mut spending = None;
    let mut closing = None;
    unsafe {
        SPENDING.publish_initial(
            allowance,
            ByteLength::new(PAGE),
            Alignment::new(PAGE).unwrap(),
            Initial {
                spending: &mut spending,
                closing: &mut closing,
            },
            Fast,
        )
    }
    .unwrap();
    let handle = spending.unwrap();
    let original = allowance.balance().unwrap();

    let mut tree = Tree {
        first_slot: 0,
        allowance,
        handle,
        nodes: [None; CAPACITY],
        count: 0,
    };
    if !VIEW_ONLY {
        direct_bytes::check(&tree, cell_pend, controls);
        fixed::check(
            &tree,
            boot,
            cell_pend,
            management_pend,
            deck_supply,
            controls,
        );
    }
    let root = if PAIRED {
        prepare_tree(&mut tree, boot, range, None, &WITNESS, |tree, writable| {
            paired_unit::map_dispatchers(tree, writable, None);
        })
    } else if !VIEW_ONLY {
        prepare_tree(
            &mut tree,
            boot,
            range,
            device_registers,
            &WITNESS,
            |tree, writable| {
                tree.identity(writable, LeafAccess::ReadWrite);
                user::map(tree);
                user_irq::map_devices(tree, &boot.device_tree_description().unwrap());
            },
        )
    } else if crate::HIGH_PEER_STACK {
        prepare_tree(&mut tree, boot, range, None, &WITNESS, |tree, writable| {
            peer_unit::map_high_stack(tree, writable);
            user::map(tree);
        })
    } else {
        prepare_working_tree(&mut tree, boot, range, device_registers, &WITNESS)
    };
    let text = (&raw const limen_test_text_start).addr() as u64;
    let read_only = (&raw const limen_test_read_only).addr() as u64;
    let writable = (&raw const limen_test_writable).addr() as u64;
    let witness = ptr::from_ref(&WITNESS).addr() as u64;
    let physical = root.store.material(root.id).unwrap().1.start();
    let charged = allowance.balance().unwrap();
    assert_eq!(charged.occupied().get(), tree.count as u64 * PAGE);

    let mut active = if VIEW_ONLY {
        let mut active =
            unsafe { Usage::prepare(root.store, root.id, &mut control, Fast) }.unwrap();
        unsafe { active.install() }.unwrap();
        active
    } else {
        check_retained_root(&tree, root, &mut control, boot)
    };
    let value: u64;
    unsafe { asm!("ld {}, 0({})", out(reg) value, in(reg) ALIAS, options(nostack, readonly)) };
    assert_eq!(value, WITNESS.0[0]);

    if !VIEW_ONLY {
        let context = Context::paged(FORMAT, physical).unwrap();
        user::check_buffer_words(&mut active);
        let saved = user::check(context);
        user::check_live_translation(&mut active, context);
        unsafe { active.restore() }.unwrap();
        user::reject_inactive_buffer(&mut active);
        let retained = active.detach(Fast).ok().unwrap();
        user::reject_wrong_root(saved);
        active = unsafe { retained.bind(&mut control, Fast) }.ok().unwrap();
        unsafe { active.install() }.unwrap();
        cell_supply.check(&tree, edge_pool);
        check_leaf(&mut active, witness, read_only, writable);
        metal::boot::treaty::write("PASS native leaf editing\n");
    }

    unsafe {
        (&raw mut WRITABLE).write_volatile(0x5678);
        assert_eq!((&raw const WRITABLE).read_volatile(), 0x5678);
    }
    let index = FORMAT.index(InternalAddress::new(text), 2).unwrap();
    assert_eq!(
        root.store.unlink_child(root.id, index, Fast),
        Err(TableError::State)
    );
    assert_eq!(active.finish(Fast), Err(TableError::State));
    assert_eq!(allowance.balance(), Ok(charged));

    static mut ASSOCIATIONS: limen_server::basis::mapping::LinkStorage<SHARE_ASSOCIATIONS> =
        limen_server::basis::mapping::LinkStorage::new();
    let nest = unsafe {
        (&mut *(&raw mut NEST)).write(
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
    static mut EXCLUSIONS: [Option<mapping::Exclusion>; 2] = [None; 2];
    static mut REQUESTS: limen_server::basis::mapping::RecoveryRequests<3> =
        limen_server::basis::mapping::RecoveryRequests::new();
    nest.track_recovery_requests(unsafe { &mut *(&raw mut REQUESTS) })
        .unwrap();
    static mut RECOVERY_SOURCES: limen_server::basis::mapping::RecoveryStorage<1> =
        limen_server::basis::mapping::RecoveryStorage::new();
    nest.track_recovery_sources(unsafe { &mut *(&raw mut RECOVERY_SOURCES) })
        .unwrap();
    nest.track_exclusions(unsafe { &mut *(&raw mut EXCLUSIONS) })
        .unwrap();
    nest.track_members(unsafe { &mut *(&raw mut MEMBERS) })
        .unwrap();
    static BOOTSTRAP: HoldingSlot<mapping::DeckPermit> = HoldingSlot::new();
    static CLOSE: DeckClose = DeckClose::new();
    static mut EFFECTS: limen_server::cross::custody::internal::Effects<SHARE_VIEWS> =
        limen_server::cross::custody::internal::Effects::new();
    let effects = unsafe { &mut *(&raw mut EFFECTS) };
    // A closed original source rejects adoption without consuming the real
    // installed Usage or its prepaid effect positions.
    static CLOSED_QUALIFICATION: mapping::Qualification = mapping::Qualification::new();
    static CLOSED_SOURCE: limen_server::cross::custody::internal::Source =
        limen_server::cross::custody::internal::Source::new(&CLOSED_QUALIFICATION);
    CLOSED_QUALIFICATION.close().unwrap();
    use limen_server::basis::{
        cage::{CageStorage, ObjectRoots},
        mapping::{NestClose, NestDestination},
    };
    static HOME: CageStorage = CageStorage::new();
    static mut ROOTS: ObjectRoots<32> = ObjectRoots::new();
    // The guest lends these permanent positions exclusively to this Nest.
    static NEST_CLOSE: NestClose = NestClose::with_roots(unsafe { &mut *(&raw mut ROOTS) });
    let home = HOME.create().unwrap();
    let destination = NestDestination::new(home.directory(), &NEST_CLOSE);
    let (active, effects, error) = nest
        .publish(
            destination,
            active,
            effects,
            &CLOSED_SOURCE,
            DeckPublication::new(RootSupply::new(deck_supply, &BOOTSTRAP), &CLOSE),
            Fast,
        )
        .err()
        .expect("closed source rejects the original Usage");
    assert_eq!(error, mapping::Error::Shut);
    assert_eq!(CLOSE.original(), Ok(None));
    assert_eq!(Context::current(), Context::paged(FORMAT, physical));
    let value: u64;
    unsafe { asm!("ld {}, 0({})", out(reg) value, in(reg) ALIAS, options(nostack, readonly)) };
    assert_eq!(value, WITNESS.0[0]);
    let (mut owner, bootstrap, _, _object) = nest
        .publish(
            destination,
            active,
            effects,
            &PROCESSOR_SOURCE,
            DeckPublication::new(RootSupply::new(deck_supply, &BOOTSTRAP), &CLOSE),
            Fast,
        )
        .ok()
        .unwrap();
    if VIEW_ONLY {
        if PAIRED {
            paired_unit::check(&mut owner, &tree, boot, range, bootstrap);
        } else if crate::PEER_UNIT_SWITCH {
            peer_unit::check(&mut owner, &tree, boot, range, bootstrap, deck_supply);
        } else {
            view_withdrawal::check(&mut owner, &tree, boot, range, cell_pend, deck_supply);
        }
        bootstrap.release().unwrap();
        deck_authority::settle(nest, owner.id(), deck_supply);
        owner.begin_delete().unwrap();
        owner.begin_drain().unwrap();
    } else {
        distinct::check(
            &mut owner,
            &tree,
            boot,
            range,
            cell_pend,
            pend_supply,
            management_pend,
            deck_supply,
        );
        let device_registers = device_registers.unwrap();
        device::with_controller(&device_tree, device_registers, |format, source, prior| {
            check_decks(nest, &mut owner, &tree, format, deck_supply);
            device::check_binding(nest, &mut owner, &tree, format, source, deck_supply);
            external_view::check(
                nest,
                &mut owner,
                &tree,
                format,
                source,
                prior,
                cell_pend,
                flat_pend,
                deck_supply,
                || {
                    device::check_group_expansion(&device_tree, device_registers, source);
                },
            );
        });
        // Keep the snapshot separate from page tables and the recovery
        // fixture's six trailing pages through both processor contexts.
        let page = BASE + (PAGES as u64 - 7) * PAGE;
        assert!(page >= BASE + (BACKING + TABLE_SLOTS) as u64 * PAGE);
        unsafe {
            payload.prepare(allowance, extent(page, page + PAGE));
        }
        let pager = check_processor_context(
            nest,
            &mut owner,
            &tree,
            boot,
            range,
            bootstrap,
            cell_pend,
            flat_pend,
            pend_supply,
            deck_supply,
            ServiceSupplies {
                routes: route_funding.pend,
                submissions: submission_funding.pend,
                signs: sign_funding.pend,
                roles: role_funding.pend,
                copies: copy_funding.pend,
                segments,
            },
            delivery_supplies,
        );
        assert_eq!(
            pend_pool.capacity().unwrap().free,
            pend_storage.geometry.slots
        );
        shared_peers::check_bare(shared_peers::Step::DeckRetired);
        check_installation_close(nest, &mut owner, &tree, boot, range, deck_supply);
        shared_peers::advance(1, shared_peers::Step::DeckReassigned);
        let other = retain_other_deck(&mut owner, &tree, deck_supply);
        let charged = allowance.balance().unwrap();
        let data_start = BASE + (PAGES as u64 - 2) * PAGE;
        assert!(data_start - 4 * PAGE >= BASE + (BACKING + TABLE_SLOTS) as u64 * PAGE);
        // Cross the boundary between two absent Sv39 root entries. Both
        // private chains are required by the same two-page Memo.
        let dynamic_address = ALIAS + (2 << 30) - PAGE;
        check_reserve_authority(&mut owner, &POOLED_RECEIVER, pend_supply, dynamic_address);
        assert_eq!(
            pend_pool.capacity().unwrap().free,
            pend_storage.geometry.slots
        );
        assert_eq!(
            edge_pool.capacity().unwrap().free,
            edge_pool.supply(edge_group).unwrap().geometry.slots
        );
        check_pooled_pend(&mut owner, &POOLED_RECEIVER, pend_supply, dynamic_address);
        check_cage_pooled_record(
            &owner,
            pend_pool,
            pend_group,
            &POOLED_RECEIVER,
            pend_supply,
            dynamic_address,
        );
        assert_eq!(
            pend_pool.capacity().unwrap().free,
            pend_storage.geometry.slots
        );
        assert_eq!(
            edge_pool.capacity().unwrap().free,
            edge_pool.supply(edge_group).unwrap().geometry.slots
        );
        let left = tree.node(1, dynamic_address);
        let left_leaf = tree.node(0, dynamic_address);
        let right = tree.node(1, dynamic_address + PAGE);
        let right_leaf = tree.node(0, dynamic_address + PAGE);
        let expanded = allowance.balance().unwrap();
        assert_eq!(
            expanded.occupied().get(),
            charged.occupied().get() + 4 * PAGE
        );
        let left = (left.store, left.id);
        let right = (right.store, right.id);
        metal::boot::treaty::write("BEGIN ordinary mapping\n");
        unsafe {
            mapping_tests::check(
                &mut owner,
                nest,
                pager,
                Some(other.1.deck()),
                allowance,
                extent(data_start, data_start + 2 * PAGE),
                extent(data_start - PAGE, data_start),
                cell_pend,
                flat_pend,
                pend_supply,
                dynamic_address,
                &[left, right],
                &[
                    (left, 511, (left_leaf.store, left_leaf.id)),
                    (right, 0, (right_leaf.store, right_leaf.id)),
                ],
                mapped,
                |address| {
                    let value: u64;
                    asm!("ld {}, 0({})", out(reg) value, in(reg) address, options(nostack, readonly));
                    value
                },
                |address, value| {
                    asm!("sd {}, 0({})", in(reg) value, in(reg) address, options(nostack));
                },
                |_, physical, observed| {
                    assert_eq!(
                        observed,
                        FORMAT.leaf(physical, 0, LeafAccess::ReadOnly).unwrap()
                    );
                },
            )
        };
        assert_eq!(allowance.balance(), Ok(expanded));
        assert_eq!(
            pend_pool.capacity().unwrap().free,
            pend_storage.geometry.slots
        );
        assert_eq!(
            edge_pool.capacity().unwrap().free,
            edge_pool.supply(edge_group).unwrap().geometry.slots
        );
        unsafe {
            mapping_tests::check_pruning(
                &mut owner,
                allowance,
                dynamic_address,
                &[left, right],
                &[
                    (left, 511, (left_leaf.store, left_leaf.id)),
                    (right, 0, (right_leaf.store, right_leaf.id)),
                ],
            )
        };
        assert_eq!(allowance.balance(), Ok(charged));
        assert_eq!(Context::current(), Context::paged(FORMAT, physical));
        let witness: u64;
        unsafe {
            asm!("ld {}, 0({})", out(reg) witness, in(reg) ALIAS, options(nostack, readonly))
        };
        assert_eq!(witness, WITNESS.0[0]);
        metal::boot::treaty::write("BEGIN owned root retirement\n");
        drain_last_deck(nest, &mut owner, &tree, boot, other, cell_pend, deck_supply);
        assert_eq!(Context::current(), Some(Context::BARE));
    }
    // More than one real subtree is owned by this root. Each refund
    // must settle before its detached original branch can disappear.
    for _ in 0..(CAPACITY * 6 + 2) {
        if unsafe { owner.advance_retirement() }.unwrap() == Progress::Retired {
            break;
        }
    }
    assert_eq!(unsafe { owner.advance_retirement() }, Ok(Progress::Retired));
    assert_eq!(Context::current(), Some(Context::BARE));
    drop(owner);
    assert_eq!(control.current().unwrap().root(), None);
    assert_eq!(unsafe { (&raw const WRITABLE).read_volatile() }, 0x5678);
    for node in tree.nodes.iter().flatten() {
        assert_eq!(node.store.locate(node.allocation), Ok(None));
    }
    assert_eq!(allowance.balance(), Ok(original));
    if !VIEW_ONLY {
        metal::boot::treaty::write(
            "PASS shared-root-close real-claimed-hart=1 owner-close=1 rejects-install=1 retains-exact-pages=1 local-return=1 original-refund=1\n",
        );
    }
    // All real supplies remain mapped until the owning translation has
    // returned to Bare. Retire each original charge independently.
    payload.refund();
    sign_funding.refund();
    role_funding.refund();
    copy_funding.refund();
    refund_pool(
        segments,
        segment_group,
        segment_source,
        segment_budget.as_ref().unwrap(),
        segment_receipt.as_ref().unwrap(),
        SEGMENT_BASE,
    );
    submission_funding.refund();
    route_funding.refund();
    pull_funding.refund();
    push_funding.refund();
    control_funding.refund();
    deck_funding.refund();
    management_supply.refund();
    flat_supply.refund();
    cell_supply.refund();
    refund_pool(
        pend_pool,
        pend_group,
        pend_source,
        pend_budget.as_ref().unwrap(),
        pend_receipt.as_ref().unwrap(),
        PEND_BASE,
    );
    refund_pool(
        edge_pool,
        edge_group,
        edge_source,
        edge_budget.as_ref().unwrap(),
        edge_receipt.as_ref().unwrap(),
        EDGE_BASE,
    );
    closing.as_ref().unwrap().revoke().unwrap();
    handle.release().unwrap();
    if VIEW_ONLY {
        let marker = if crate::PEER_UNIT_SWITCH {
            "PASS peer-unit-switch supplies-restored=1\n"
        } else {
            "PASS view-withdrawal supplies-restored=1\n"
        };
        metal::boot::treaty::write(marker);
    } else {
        metal::boot::treaty::write(
            "PASS owned sv39 image-rx-ro-rw=1 ram=1 dtb=1 native-root=1 alias=1 restore=1 refund=1\n",
        );
    }
}

#[inline(never)]
fn refund_pool<T>(
    pool: &Pool<'_, T>,
    group: GroupId,
    source: &Allocator,
    budget: &Allowance,
    receipt: &GroupReceipt,
    base: u64,
) {
    let original = pool.supply(group).unwrap();
    assert_eq!(budget.balance().unwrap().occupied().get(), PAGE);
    assert_eq!(pool.shut(group), Ok(pool_material::group_extent_at(base)));
    // The caller already restored Bare and settled the actual objects.
    unsafe { pool.begin_return(group, Fast) }.unwrap();
    let Retirement::Returning(recovered) = pool.retirement(&mut 0, 1).unwrap() else {
        panic!("missing original Pool return");
    };
    let refund = source.finish_return(original.retirement, Fast).unwrap();
    assert_eq!(refund.allocation, original.allocation);
    assert_eq!(refund.physical, pool_material::group_extent_at(base));
    assert_eq!(pool.finish_return(recovered, Fast), Ok(refund));
    assert_eq!(budget.balance().unwrap().occupied().get(), 0);
    receipt.acknowledge(pool).unwrap();
}

#[inline(never)]
fn check_reserve_authority(
    owner: &mut Custody<'_, '_>,
    receiver: &'static HoldingSlot<NestReserve>,
    supply: &'static PendPool<NestReserve>,
    start: u64,
) {
    let page = |start| {
        InternalRange::new(
            InternalAddress::new(start),
            InternalAddress::new(start + PAGE),
        )
        .unwrap()
    };
    let window = page(start);
    let (original, revoker) = owner
        .reserve_issuer()
        .issue_reserve(
            RootSupply::new(supply, receiver),
            limen_server::basis::nest::logical_range(window),
            Fast,
        )
        .unwrap();
    assert_eq!(
        owner.reserve_span_authorized(
            limen_server::basis::nest::logical_range(page(start + PAGE)),
            original,
            Fast
        ),
        Err(mapping::Error::Scope)
    );
    let span = owner
        .reserve_span_authorized(
            limen_server::basis::nest::logical_range(window),
            original,
            Fast,
        )
        .unwrap();
    revoker.revoke().unwrap();
    assert_eq!(
        owner.reserve_span_authorized(
            limen_server::basis::nest::logical_range(window),
            original,
            Fast
        ),
        Err(mapping::Error::Pend(pend::Error::Revoked))
    );
    assert_eq!(
        owner.nest().observe_span(span).unwrap().range,
        limen_server::basis::nest::logical_range(window)
    );
    owner.nest().begin_release_span(span).unwrap();
    owner.finish_release_span(span).unwrap();
    original.release().unwrap();
    reserve_root(owner, supply, original.pend_id())
        .reclaim(Fast)
        .unwrap();

    let (reissued, _) = owner
        .reserve_issuer()
        .issue_reserve(
            RootSupply::new(supply, receiver),
            limen_server::basis::nest::logical_range(window),
            Fast,
        )
        .unwrap();
    assert!(matches!(revoker.revoke(), Err(pend::Error::Receiver)));
    assert_eq!(
        owner.reserve_span_authorized(
            limen_server::basis::nest::logical_range(window),
            original,
            Fast
        ),
        Err(mapping::Error::Pend(pend::Error::Receiver))
    );
    let next = owner
        .reserve_span_authorized(
            limen_server::basis::nest::logical_range(window),
            reissued,
            Fast,
        )
        .unwrap();
    assert_ne!(next, span);
    owner.nest().begin_release_span(next).unwrap();
    owner.finish_release_span(next).unwrap();

    let space = RESERVE_SPACE.create().unwrap();
    let source = CageSource::from_owner(&space);
    let receive = space.reserve().unwrap();
    let shared = owner
        .reserve_issuer()
        .share_reserve(reissued, &SHARE_RECEIVER, Fast)
        .unwrap();
    assert_eq!(reissued.pend_id(), shared.pend_id());
    assert!(matches!(
        owner
            .reserve_issuer()
            .transfer_reserve(shared, receiver, Fast),
        Err(mapping::Error::Pend(pend::Error::Installed))
    ));
    let direct = owner
        .reserve_issuer()
        .transfer_reserve(shared, &TRANSFER_RECEIVER, Fast)
        .unwrap();
    assert_eq!(reissued.pend_id(), direct.pend_id());
    assert_eq!(shared.release(), Err(pend::Error::Exhausted));
    let moved =
        transfer_reserve_to_cage(&owner.reserve_issuer(), direct, &space, receive, Fast).unwrap();
    assert_eq!(direct.release(), Err(pend::Error::Exhausted));
    assert_eq!(space.receipts().result(receive), Ok(Some(moved)));
    let child_receive = space.reserve().unwrap();
    assert!(matches!(
        derive_reserve_to_cage(
            &owner.reserve_issuer(),
            reissued,
            supply,
            &space,
            child_receive,
            limen_server::basis::nest::logical_range(page(start + PAGE)),
            Fast,
        ),
        Err(DeliveryError::Nest(mapping::Error::Scope)),
    ));
    assert_eq!(space.receipts().result(child_receive), Ok(None));
    let (child, child_revocation) = derive_reserve_to_cage(
        &owner.reserve_issuer(),
        reissued,
        supply,
        &space,
        child_receive,
        limen_server::basis::nest::logical_range(window),
        Fast,
    )
    .unwrap();
    let vacant = [space.reserve().unwrap(), space.reserve().unwrap()];
    assert_eq!(space.reserve(), Err(cage::Error::Capacity));
    for slot in vacant {
        assert_eq!(space.receipts().cancel(slot), Ok(Cancel::Cancelled));
        assert_eq!(space.receipts().result(slot), Err(cage::Error::Cancelled));
        space.receipts().forget(slot).unwrap();
    }
    assert_eq!(space.receipts().cancel(receive), Ok(Cancel::Delivered));
    let peer = PEER_SPACE.create().unwrap();
    let peer_source = CageSource::from_owner(&peer);
    let peer_receive = peer.reserve().unwrap();
    let transferred = transfer_reserve_to_cage(
        &owner.reserve_issuer(),
        (source, moved),
        &peer,
        peer_receive,
        Fast,
    )
    .unwrap();
    let authorized = reserve_nest_span(
        (peer_source, transferred),
        &mut *owner,
        limen_server::basis::nest::logical_range(window),
        Fast,
    )
    .unwrap();
    owner.nest().begin_release_span(authorized).unwrap();
    owner.finish_release_span(authorized).unwrap();
    peer_source.release(transferred, Fast).unwrap();
    peer.receipts().forget(peer_receive).unwrap();
    peer.begin_close().unwrap();
    for _ in 0..8 {
        assert_eq!(peer.advance_close(Fast), Ok(CloseProgress::Pending));
    }
    assert_eq!(peer.advance_close(Fast), Ok(CloseProgress::Retired));
    assert_eq!(space.receipts().result(receive), Ok(Some(moved)));
    assert_eq!(
        reserve_nest_span(
            (source, moved),
            &mut *owner,
            limen_server::basis::nest::logical_range(window),
            Fast
        ),
        Err(DeliveryError::Source(SourceError::Cage(
            cage::Error::StaleHandle
        ))),
    );
    let authorized = reserve_nest_span(
        (source, child),
        &mut *owner,
        limen_server::basis::nest::logical_range(window),
        Fast,
    )
    .unwrap();
    let child_id = child_revocation.revoke().unwrap().pend_id();
    drop(child_revocation);
    let mut cursor = RecordCursor::default();
    let RecordDiscovery::Found(record) = supply.discover_child(&mut cursor, 64).unwrap() else {
        panic!("the actual pool retains the derived branch");
    };
    assert_eq!(record.pend_id(), child_id);
    let sweep = record.resume_revocation().unwrap().unwrap();
    assert_eq!(sweep.pend_id(), child_id);
    assert_eq!(
        owner.nest().locate(owner.id()).advance_revoke(&sweep, Fast),
        Ok(mapping::RevocationProgress::Pending),
    );
    assert_eq!(
        unsafe { owner.advance_revoked_span(authorized, Fast) },
        Ok(Progress::Retired),
    );
    space.receipts().forget(receive).unwrap();
    space.receipts().forget(child_receive).unwrap();
    space.begin_close().unwrap();
    let successor = RESERVE_SPACE.resume_close().unwrap().unwrap();
    for _ in 0..8 {
        assert_eq!(successor.advance_close(Fast), Ok(CloseProgress::Pending));
    }
    assert_eq!(successor.advance_close(Fast), Ok(CloseProgress::Retired));
    record.reclaim(Fast).unwrap();
    reissued.release().unwrap();
    reserve_root(owner, supply, reissued.pend_id())
        .reclaim(Fast)
        .unwrap();
    metal::boot::treaty::write(
        "PASS nest-reserve-authority scope=1 revoke=1 stale=1 settlement=1 share=1 transfer=1 derive=1 space=1\n",
    );
}

#[inline(never)]
fn check_pooled_pend(
    owner: &mut Custody<'_, '_>,
    receiver: &'static HoldingSlot<NestReserve>,
    supply: &'static PendPool<NestReserve>,
    start: u64,
) {
    let address = InternalAddress::new(start);
    let window = address.range(ByteLength::new(PAGE)).unwrap();
    let (holding, revoker) = owner
        .reserve_issuer()
        .issue_reserve(
            RootSupply::new(supply, receiver),
            limen_server::basis::nest::logical_range(window),
            Fast,
        )
        .unwrap();
    let span = owner
        .reserve_span_authorized(
            limen_server::basis::nest::logical_range(window),
            holding,
            Fast,
        )
        .unwrap();
    let sweep = revoker.revoke().unwrap();
    let root = reserve_root(owner, supply, holding.pend_id());
    holding
        .with_borrow(Fast, |borrow| {
            assert_eq!(
                owner.nest().locate(owner.id()).advance_revoke(&sweep, Fast),
                Ok(mapping::RevocationProgress::Pending)
            );
            assert_eq!(
                unsafe { owner.advance_revoked_span(span, Fast) },
                Ok(Progress::Retired)
            );
            assert_eq!(
                owner.nest().locate(owner.id()).advance_revoke(&sweep, Fast),
                Ok(mapping::RevocationProgress::Settled)
            );
            assert!(borrow.observe().unwrap().revoked);
            holding.release().unwrap();
            assert_eq!(root.reclaim(Fast), Err(pend::Error::References));
        })
        .unwrap();
    root.reclaim(Fast).unwrap();
    let (next, _) = owner
        .reserve_issuer()
        .issue_reserve(
            RootSupply::new(supply, receiver),
            limen_server::basis::nest::logical_range(window),
            Fast,
        )
        .unwrap();
    assert_ne!(next.pend_id(), holding.pend_id());
    assert_eq!(holding.release(), Err(pend::Error::Receiver));
    next.release().unwrap();
    reserve_root(owner, supply, next.pend_id())
        .reclaim(Fast)
        .unwrap();
}

#[inline(never)]
fn check_cage_pooled_record(
    owner: &Custody<'_, '_>,
    pool: &'static RecordPool,
    group: GroupId,
    receiver: &'static HoldingSlot<NestReserve>,
    supply: &'static PendPool<NestReserve>,
    start: u64,
) {
    let slots = pool.capacity().unwrap().free;
    let window = InternalAddress::new(start)
        .range(ByteLength::new(PAGE))
        .unwrap();
    let (parent, parent_revoker) = owner
        .reserve_issuer()
        .issue_reserve(
            RootSupply::new(supply, receiver),
            limen_server::basis::nest::logical_range(window),
            Fast,
        )
        .unwrap();
    let cage = EXTRA_SPACE.create().unwrap();
    let observer = cage.receipts();
    let receive = cage.reserve().unwrap();

    smp::with_pend_pool_held(pool, || {
        assert!(matches!(
            derive_reserve_to_cage(
                &owner.reserve_issuer(),
                parent,
                supply,
                &cage,
                receive,
                limen_server::basis::nest::logical_range(window),
                Fast
            ),
            Err(DeliveryError::Acquire(
                limen_server::utils::sync::treaty::TurnAcquireError::Busy
            ))
        ));
        assert_eq!(observer.result(receive), Ok(None));
    });
    assert_eq!(pool.capacity().unwrap().free + 1, slots);

    // Exhaust the actual shared supply while preserving the pending
    // receive and original parent holding for a later retry.
    let mut reservations =
        [const { None }; PAGE as usize / core::mem::size_of::<Stable<Pend<NestReserve>>>()];
    for reservation in &mut reservations[..slots - 1] {
        pool.reserve(reservation).unwrap();
    }
    assert_eq!(pool.capacity().unwrap().free, 0);
    assert!(matches!(
        derive_reserve_to_cage(
            &owner.reserve_issuer(),
            parent,
            supply,
            &cage,
            receive,
            limen_server::basis::nest::logical_range(window),
            Fast
        ),
        Err(DeliveryError::Cage(cage::Error::Pend(pend::Error::Pool(
            pool::Error::Full
        ))))
    ));
    assert_eq!(observer.result(receive), Ok(None));
    assert!(matches!(
        supply.discover_child(&mut RecordCursor::default(), 64),
        Ok(RecordDiscovery::End)
    ));
    assert_eq!(pool.capacity().unwrap().free, 0);
    for reservation in reservations.into_iter().flatten() {
        reservation.cancel().ok().unwrap();
    }
    let (handle, revoker) = derive_reserve_to_cage(
        &owner.reserve_issuer(),
        parent,
        supply,
        &cage,
        receive,
        limen_server::basis::nest::logical_range(window),
        Fast,
    )
    .unwrap();
    let child_id = revoker.pend_id();
    drop(revoker);
    assert_eq!(observer.result(receive), Ok(Some(handle)));
    assert_eq!(pool.capacity().unwrap().free + 2, slots);
    let recover = || {
        let mut cursor = RecordCursor::default();
        // One actual group: this bound covers every slot and the end.
        for _ in 0..slots + 2 {
            match supply.advance_child_reclamation(&mut cursor, 64, Fast)? {
                RetirementProgress::Found(id) => {
                    assert_eq!(id, child_id);
                    return Ok(1);
                }
                RetirementProgress::End => return Ok(0),
                RetirementProgress::More => {}
            }
        }
        panic!("bounded recovery did not finish its pass")
    };
    assert_eq!(recover(), Ok(0));
    assert_eq!(pool.shut(group), Err(pool::Error::Busy));

    // Resume the original root sweep. The child has no record receipt;
    // its original pool and the Cage's held contribution keep it discoverable.
    parent_revoker.revoke().unwrap();
    drop(parent_revoker);
    for expected in [
        mapping::RevocationProgress::Pending,
        mapping::RevocationProgress::Pending,
        mapping::RevocationProgress::Settled,
    ] {
        let sweep = reserve_root(owner, supply, parent.pend_id())
            .resume_revocation()
            .unwrap()
            .unwrap();
        assert_eq!(
            owner.nest().locate(owner.id()).advance_revoke(&sweep, Fast),
            Ok(expected)
        );
    }
    parent.release().unwrap();
    assert_eq!(
        reserve_root(owner, supply, parent.pend_id()).reclaim(Fast),
        Err(pend::Error::References)
    );

    assert_eq!(recover(), Err(pend::Error::Installed));
    CageSource::from_owner(&cage).release(handle, Fast).unwrap();
    smp::with_pend_pool_held(pool, || {
        assert_eq!(recover(), Err(pend::Error::Acquire(TurnAcquireError::Busy)));
    });
    assert_eq!(pool.capacity().unwrap().free + 2, slots);
    assert_eq!(recover(), Ok(1));
    assert_eq!(recover(), Ok(0));
    assert_eq!(pool.capacity().unwrap().free + 1, slots);
    reserve_root(owner, supply, parent.pend_id())
        .reclaim(Fast)
        .unwrap();
    assert_eq!(pool.capacity().unwrap().free, slots);
    observer.forget(receive).unwrap();
    cage.begin_close().unwrap();
    let close = EXTRA_SPACE.resume_close().unwrap().unwrap();
    for _ in 0..8 {
        assert_eq!(close.advance_close(Fast), Ok(CloseProgress::Pending));
    }
    assert_eq!(close.advance_close(Fast), Ok(CloseProgress::Retired));
    metal::boot::treaty::write(
        "PASS cage-pooled-record supply-busy=1 reclaim-busy=1 full=1 settled-first=1 rediscovered=1 returned=1\n",
    );
}
