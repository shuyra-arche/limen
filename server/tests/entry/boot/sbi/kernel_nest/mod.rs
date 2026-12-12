//! An admitted Major carries the real, funded successor through M1 and lets
//! the original installed-use owner publish it as the first Kernel Nest.
use core::{arch::asm, fmt::Write, mem::MaybeUninit, ptr};
use guest::Boot;
use metal_riscv64::mmu::boot::{DESCRIPTION, Image, STABLE, Tables};
use {
    limen_server::{
        basis::{
            cage::{CageOwner, CageStorage, ObjectRoots},
            nest::{
                self, DeckClose, DeckPermit, DeckPublication, DeckStorage, LinkStorage,
                MemoStorage, Nest, NestClose, NestDestination, SpanStorage, ViewStorage,
            },
            pend::{EdgeMaterial, HoldingAccess, HoldingSlot, Pend, PendPool, RootSupply},
        },
        cross::custody::internal::{Effects, Source},
        utils::{
            allocator::treaty::{
                Allowance, RegionDescription,
                pool::{GroupReceipt, GroupSlot, Pool, Stable},
            },
            sync::treaty::TurnMode::Fast,
        },
    },
    metal::{
        boot::treaty,
        description::treaty::devicetree::DeviceTree,
        memory::mmu::{
            internal::riscv64::{
                context::Context,
                description::RiscvMmu,
                installation::{admit_boot_successor, admit_context},
            },
            treaty::{LeafAccess, LocalContext, SwitchError},
        },
        processor::treaty::{BootEntry, RiscvCpus, Terminal},
    },
};
use {
    limen_treaty::model::{NestAddress, NestRange},
    metal::model::ByteLength,
};

#[path = "../../material/memory.rs"]
mod memory;
#[path = "../../material/pool.rs"]
mod pool;
use memory::{extent, mapped, retirement};
mod private_stack;
mod production;
mod tables;
mod witness;

const PAGE: u64 = 4096;
const STACK_PAGES: u64 = 16;
const DTB_VA: u64 = DESCRIPTION as u64;
const ROOT_ONLY: u64 = DTB_VA + PAGE;
const PRIVATE: u64 = 0x0040_0000;
const EDGES: u64 = 0x8462_0000;
const DECKS: u64 = EDGES + 2 * PAGE;
const EARLY_TABLES: u64 = production::window_end();
const EARLY_TABLES_END: u64 = EARLY_TABLES + core::mem::size_of::<Tables>() as u64;

static mut EARLY: Tables = Tables::empty();
static HOME: CageStorage = CageStorage::new();
static mut ROOTS: ObjectRoots<3> = ObjectRoots::new();
static CLOSE: NestClose = NestClose::with_roots(unsafe { &mut *(&raw mut ROOTS) });
static QUALIFICATION: nest::Qualification = nest::Qualification::new();
static CLOSED: nest::Qualification = nest::Qualification::new();
static SOURCE: Source = Source::new(&QUALIFICATION);
static REJECT: Source = Source::new(&CLOSED);
static DECK_CLOSE: DeckClose = DeckClose::new();
static DECK_HOLDING: HoldingSlot<DeckPermit> = HoldingSlot::new();
static mut EFFECTS: Effects<1> = Effects::new();
static mut SPANS: SpanStorage<1> = SpanStorage::new();
static mut MAPS: MemoStorage<1> = MemoStorage::new();
static mut VIEWS: ViewStorage<1> = ViewStorage::new();
static mut DECK_INDEX: DeckStorage<1> = DeckStorage::new();
static mut LINKS: LinkStorage<1> = LinkStorage::new();
static mut NEST: MaybeUninit<Nest> = MaybeUninit::uninit();
static mut EDGE_GROUP: [GroupSlot<'static, EdgeMaterial>; 1] = [GroupSlot::EMPTY];
static mut EDGE_POOL: MaybeUninit<Pool<'static, EdgeMaterial>> = MaybeUninit::uninit();
type LocalRecords = Stable<Pend<DeckPermit>>;
static mut DECK_GROUP: [GroupSlot<'static, LocalRecords>; 1] = [GroupSlot::EMPTY];
static mut DECK_POOL: MaybeUninit<Pool<'static, LocalRecords>> = MaybeUninit::uninit();
static mut DECK_SUPPLY: MaybeUninit<PendPool<DeckPermit>> = MaybeUninit::uninit();

unsafe extern "C" {
    static limen_test_image_entry: u8;
    static limen_test_read_only: u8;
    static limen_test_writable: u8;
    static _limen_low_edge: u8;
}

struct Funding {
    supply: &'static PendPool<DeckPermit>,
    allowances: [Allowance; 2],
    _receipts: [GroupReceipt; 2],
}

fn fund(boot: &Boot<'_>) -> Funding {
    let (mut edge_allocation, mut edge_allowance, mut edge_receipt) = (None, None, None);
    let (mut deck_allocation, mut deck_allowance, mut deck_receipt) = (None, None, None);
    unsafe {
        let (edges, _, _) = pool::install_at(
            boot,
            EDGES,
            &mut *(&raw mut EDGE_GROUP),
            &mut edge_allocation,
            &mut edge_allowance,
            &mut edge_receipt,
        );
        let edges = (&mut *(&raw mut EDGE_POOL)).write(edges);
        let (records, _, _) = pool::install_at(
            boot,
            DECKS,
            &mut *(&raw mut DECK_GROUP),
            &mut deck_allocation,
            &mut deck_allowance,
            &mut deck_receipt,
        );
        let records = (&mut *(&raw mut DECK_POOL)).write(records);
        let supply = (&mut *(&raw mut DECK_SUPPLY)).write(PendPool::new(records, edges));
        Funding {
            supply,
            allowances: [edge_allowance.unwrap(), deck_allowance.unwrap()],
            _receipts: [edge_receipt.unwrap(), deck_receipt.unwrap()],
        }
    }
}

struct Handoff {
    entry: Option<BootEntry>,
    original: Context,
    description: RiscvMmu<'static>,
    terminal: Terminal,
    original_image: usize,
    tree: tables::Owner,
    cage: CageOwner,
    funding: Funding,
    stack: Option<private_stack::Funding>,
    successor: Option<boot::Successor<Machine>>,
    first: Option<(private_stack::ArgumentPages, production::Funding)>,
    early_tables: Option<RegionDescription>,
}

use limen_server::entry::boot;
use metal::processor::treaty::Major;
pub(crate) struct Machine(metal::memory::mmu::internal::layout::Pages);

unsafe impl boot::Platform for Machine {
    unsafe fn reserve(boot: &Boot<'_>) -> (Self, boot::Geometry) {
        let description = boot.device_tree().unwrap();
        let low_entry = (&raw const limen_test_image_entry).addr();
        let stable = (&raw const _limen_low_edge).addr();
        let end = EARLY_TABLES_END;
        let window = extent(tables::range().start().get(), end);
        let dtb_pages = extent(
            (description.start as u64) & !(PAGE - 1),
            (description.end as u64 + PAGE - 1) & !(PAGE - 1),
        );
        use metal::memory::mmu::internal::layout::Pages;
        // Separate dedicated RAM after the last paid table. No equal-
        // address mapping of this page survives in the successor root.
        let direct = extent(end, end + PAGE);
        let evidence = retirement(boot, direct);
        let mut supply = [None];
        let regions = boot
            .regions(ByteLength::new(PAGE), Some(&evidence), &mut supply)
            .unwrap();
        assert_eq!(regions.entries().next().unwrap().physical, direct);
        let retained = [
            Pages::new(low_entry as u64, stable as u128).unwrap(),
            Pages::new(window.start().get(), window.end().get().into()).unwrap(),
            Pages::new(dtb_pages.start().get(), dtb_pages.end().get().into()).unwrap(),
        ];
        let geometry = unsafe {
            production::runtime::geometry(
                boot.processor(),
                production::peer(boot),
                STABLE as u64 + 0x40000,
                Pages::new(PAGE, 1 << 38).unwrap(),
                &retained,
                // Full inherited Sv39 root branch, including vacant leaves.
                Pages::new(2 << 30, 3 << 30).unwrap(),
                Pages::new(end, (end + PAGE).into()).unwrap(),
                Pages::new(
                    private_stack::ARGUMENT_RAM,
                    private_stack::window_end().into(),
                )
                .unwrap(),
            )
        };
        let protected = geometry.protected;

        (Self(protected), geometry)
    }
    fn install(
        self,
        boot: &Boot<'_>,
        major: Major,
        cage: CageOwner,
        successor: boot::Successor<Self>,
    ) -> ! {
        production::runtime::check(production::peer(boot), self.0);
        construct(boot, major, cage, Some(successor))
    }
    unsafe fn install_minor(processor: usize) {
        production::install_minor(processor)
    }
    fn retire(departure: boot::Departure) {
        production::retire(departure)
    }
}

#[allow(dead_code)] // Standalone mapping images share this machine.
pub(super) fn check(mut boot: Boot<'_>) -> ! {
    let major = boot.take_major().unwrap();
    let cage = boot
        .take_root_cage_seed()
        .unwrap()
        .publish(&HOME)
        .ok()
        .unwrap();
    construct(&boot, major, cage, None)
}

fn construct(
    boot: &Boot<'_>,
    major: Major,
    cage: CageOwner,
    successor: Option<boot::Successor<Machine>>,
) -> ! {
    let description = boot.device_tree().expect("original DTB");
    let header = unsafe { ptr::with_exposed_provenance::<u64>(description.start).read_volatile() };
    let terminal = boot.terminal();
    // This fixture retains the actual immutable DTB at its original VA
    // under both roots, excludes it from all allocators, and never returns.
    // Keep the original NodeId valid for the permanent installed owner.
    let bytes: &'static [u8] = unsafe {
        core::slice::from_raw_parts(
            ptr::with_exposed_provenance(description.start),
            description.len(),
        )
    };
    let dtb = DeviceTree::new(bytes).unwrap();
    let cpus = RiscvCpus::read(&dtb).unwrap().unwrap();
    let cpu = cpus.cpu(boot.processor() as u64).unwrap();
    let mmu = RiscvMmu::describe(&cpu).unwrap().unwrap();
    let image = boot.image();
    let boot_stack = boot.stack_range();
    let low_entry = core::hint::black_box((&raw const limen_test_image_entry).addr());
    let low_read_only = (&raw const limen_test_read_only).addr();
    let low_writable = (&raw const limen_test_writable).addr();
    let stable = (&raw const _limen_low_edge).addr();
    assert_eq!(low_entry as u64, image.start().get());
    assert_eq!(image.end().get() - stable as u64, (2 + STACK_PAGES) * PAGE);

    let end = if crate::DISPATCHER_HANDOFF {
        EARLY_TABLES_END
    } else if crate::PRIVATE_STACK_HANDOFF {
        private_stack::window_end()
    } else {
        DECKS + 2 * PAGE
    };
    let window = extent(tables::range().start().get(), end);
    let dtb_pages = extent(
        (description.start as u64) & !(PAGE - 1),
        (description.end as u64 + PAGE - 1) & !(PAGE - 1),
    );
    assert_eq!(successor.is_some(), crate::DISPATCHER_HANDOFF);
    let _scope = retirement(boot, window);
    let early_tables = crate::DISPATCHER_HANDOFF.then(|| {
        // Discover the provenance while the private supply is still virgin.
        // This observation does not admit it to the successor's allocator.
        let scope = extent(EARLY_TABLES, EARLY_TABLES_END);
        let evidence = retirement(boot, scope);
        let mut storage = [None];
        let regions = boot
            .regions(ByteLength::new(PAGE), Some(&evidence), &mut storage)
            .unwrap();
        let description = regions.entries().next().unwrap();
        assert_eq!(description.physical, scope);
        description
    });
    let mut tree = tables::Trees::qualify(boot, early_tables);
    let funding = fund(boot);
    let stack = crate::PRIVATE_STACK_HANDOFF.then(|| private_stack::fund(boot));
    CLOSED.close().unwrap();
    let first = crate::DISPATCHER_HANDOFF.then(|| {
        (
            private_stack::prepare_arguments(private_stack::fund(boot), &cage),
            production::fund(boot),
        )
    });

    tree.identity(
        extent(low_entry as u64, low_read_only as u64),
        LeafAccess::ReadExecute,
    );
    tree.identity(
        extent(low_read_only as u64, low_writable as u64),
        LeafAccess::ReadOnly,
    );
    use limen_server::entry::boot::Occupant;
    let guards = [Occupant::MajorStack, Occupant::TrapStack].map(|kind| {
        let start = boot
            .exclusions()
            .entries()
            .find(|e| e.occupant == kind)
            .unwrap()
            .physical
            .start()
            .get();
        assert!(start.is_multiple_of(PAGE));
        start.checked_sub(PAGE).unwrap()
    });
    for page in (low_writable as u64..stable as u64).step_by(PAGE as usize) {
        if !guards.contains(&page) {
            tree.map(page, page, LeafAccess::ReadWrite);
        }
    }
    // The authority keeps only this qualified boot window (not all RAM)
    // usable while the original allocator and table views remain borrowed.
    if crate::DISPATCHER_HANDOFF {
        tree.identity(
            extent(window.start().get(), private_stack::ARGUMENT_RAM),
            LeafAccess::ReadWrite,
        );
        tree.identity(
            extent(private_stack::window_end(), end),
            LeafAccess::ReadWrite,
        );
    } else {
        tree.identity(window, LeafAccess::ReadWrite);
    }
    tree.map(STABLE as u64, stable as u64, LeafAccess::ReadExecute);
    tree.map(
        STABLE as u64 + PAGE,
        stable as u64 + PAGE,
        LeafAccess::ReadOnly,
    );
    for n in 0..STACK_PAGES {
        tree.map(
            STABLE as u64 + (3 + n) * PAGE,
            stable as u64 + (2 + n) * PAGE,
            LeafAccess::ReadWrite,
        );
    }
    assert!(
        boot.dtb_memory()
            .unwrap()
            .ram()
            .any(|ram| ram.covers(dtb_pages))
    );
    tree.identity(dtb_pages, LeafAccess::ReadOnly);
    tree.map(DTB_VA, dtb_pages.start().get(), LeafAccess::ReadOnly);
    // Same immutable bytes demonstrate a leaf available only in the new root.
    tree.map(ROOT_ONLY, stable as u64 + PAGE, LeafAccess::ReadOnly);
    if crate::DISPATCHER_HANDOFF {
        production::runtime::plan()
            .populate(
                metal_riscv64::mmu::format::internal(tables::FORMAT),
                |va, pa, access, memory| {
                    assert_eq!(memory, metal::memory::mmu::treaty::Memory::Normal);
                    tree.map(va.get(), pa.get(), access);
                    Ok::<_, ()>(())
                },
            )
            .unwrap();
        production::map_user(&mut tree);
    }
    let tree = tree.finish();
    let image_layout = Image {
        low_entry,
        low_read_only,
        low_writable,
        stable_load: stable,
        stable_entry: STABLE,
        stable_vector: STABLE + 0x100,
    };
    let tables = unsafe {
        if let Some(region) = early_tables {
            let tables =
                ptr::with_exposed_provenance_mut::<Tables>(region.physical.start().get() as usize);
            tables.write(Tables::empty());
            &mut *tables
        } else {
            &mut *(&raw mut EARLY)
        }
    };
    let prepared = unsafe {
        image_layout.prepare_with_ram(image, description, boot_stack, Some(window), tables)
    }
    .expect("bounded early transition");
    if let Some(region) = early_tables {
        assert_eq!(prepared.table_storage(), region.physical);
    }
    let original = prepared.context();
    let high_stack =
        STABLE + 3 * PAGE as usize..STABLE + (3 + STACK_PAGES) as usize * PAGE as usize;
    let entry = unsafe { major.prepare_boot_entry(original, STABLE + 0x100, high_stack) }
        .ok()
        .expect("original Major authorizes the exact boot entry");
    let mut handoff = Handoff {
        entry: Some(entry),
        original,
        description: mmu,
        terminal,
        original_image: stable,
        tree,
        cage,
        funding,
        stack,
        successor,
        first,
        early_tables,
    };
    assert_eq!(Context::current(), Some(Context::BARE));
    let input = if crate::DISPATCHER_HANDOFF {
        static mut HANDOFF: MaybeUninit<Handoff> = MaybeUninit::uninit();
        unsafe { (&mut *(&raw mut HANDOFF)).write(handoff) as *mut Handoff }
    } else {
        &raw mut handoff
    };
    let result = unsafe { prepared.enter(header, [adopt as *const () as usize, input.addr()]) };
    panic!("no confirmed early switch: {:?}", result);
}

#[inline(never)]
unsafe extern "C" fn adopt(handoff: *mut Handoff, header: usize, expected: u64) -> ! {
    let handoff = unsafe { &mut *handoff };
    let Handoff {
        entry,
        original,
        description,
        terminal,
        original_image,
        tree,
        cage,
        funding,
        stack,
        successor,
        first,
        early_tables,
    } = handoff;
    let current = Context::paged(tables::FORMAT, tree.physical).unwrap();
    let original = *original;
    assert_eq!(Context::current(), Some(original));
    assert_ne!(original, current);
    let major = entry
        .take()
        .unwrap()
        .confirm()
        .ok()
        .expect("actual high entry installed");
    let (custody, grant) = publish_root(*description, original, current, tree, cage, funding);
    let (sp, vector): (usize, usize);
    unsafe {
        asm!("mv {}, sp", "csrr {}, stvec", out(reg) sp, out(reg) vector, options(nostack, nomem))
    };
    let address = NestAddress::new(PRIVATE);
    if stack.is_none() && successor.is_none() {
        custody
            .reserve_span(NestRange::new(address, NestAddress::new(PRIVATE + PAGE)).unwrap())
            .unwrap();
    }
    let occupied = NestRange::new(
        NestAddress::new(STABLE as u64),
        NestAddress::new(STABLE as u64 + PAGE),
    )
    .unwrap();
    assert!(custody.reserve_span(occupied).is_err());
    // This one-shot fixture keeps the installed custody until native completion.
    core::hint::black_box(&custody);
    if let Some(mut console) = treaty::console() {
        let _ = writeln!(
            console,
            "M2 RV64 predecessor={:#x} successor={:#x} charged-table-pages={} high-sp={:#x} vector={:#x} private-va={:#x}",
            original.bits(),
            current.bits(),
            tree.charged / PAGE,
            sp,
            vector,
            PRIVATE
        );
    }
    if let Some(stack) = stack.take() {
        let mapping = private_stack::check(tree, custody, stack, cage);
        assert_eq!(Context::current(), Some(current));
        private_stack::run(major, custody, mapping, grant, *terminal, current.bits());
    }
    if let Some(successor) = successor.take() {
        let (arguments, funding) = first.take().unwrap();
        let writer = arguments.writer(tree, custody);
        let early_tables = tree.boot_tables(early_tables.take().unwrap());
        production::enter(
            successor,
            major,
            custody,
            grant,
            current,
            writer,
            (&funding, early_tables),
        );
    }
    unsafe { witness::finish(current.bits(), header, expected, *original_image) }
}

// Keep root admission's temporary ownership and Turn working sets off the
// stack while normal Cell and Unit founding run.
#[inline(never)]
fn publish_root(
    description: RiscvMmu<'static>,
    original: Context,
    current: Context,
    tree: &mut tables::Owner,
    cage: &CageOwner,
    funding: &Funding,
) -> (
    &'static mut private_stack::ResidentCustody,
    HoldingAccess<DeckPermit>,
) {
    let mut ordinary = unsafe { admit_context(description) }.unwrap();
    let root = tree.retained.take().unwrap();
    let (root, _wrong_scope) = unsafe { root.bind(&mut ordinary, Fast) }
        .err()
        .expect("ordinary admission may not replace a paged predecessor");
    drop(ordinary);
    assert!(matches!(
        unsafe { admit_boot_successor(description, current) },
        Err(SwitchError::Current)
    ));
    static mut LOCAL: MaybeUninit<LocalContext<'static>> = MaybeUninit::uninit();
    let local = unsafe {
        (&mut *(&raw mut LOCAL)).write(admit_boot_successor(description, original).unwrap())
    };
    let root_id = root.id();
    let mut active = unsafe { root.bind(local, Fast) }.ok().unwrap();
    let (sp, vector): (usize, usize);
    unsafe {
        asm!("mv {}, sp", "csrr {}, stvec", out(reg) sp, out(reg) vector, options(nostack, nomem))
    };
    assert!(
        (STABLE + 3 * PAGE as usize..STABLE + (3 + STACK_PAGES) as usize * PAGE as usize)
            .contains(&sp)
    );
    assert_eq!(vector, STABLE + 0x100);
    if crate::DISPATCHER_HANDOFF {
        unsafe { active.retain_layout(production::runtime::plan()) }.unwrap();
    }
    unsafe { active.install() }.unwrap();
    assert_eq!(Context::current(), Some(current));
    // An installed tree cannot be detached and refunded.
    let (active, _) = active
        .detach(Fast)
        .err()
        .expect("live native use keeps the original root");

    let nest = unsafe {
        (&mut *(&raw mut NEST)).write(
            Nest::new(
                &mut *(&raw mut SPANS),
                &mut *(&raw mut MAPS),
                &mut *(&raw mut VIEWS),
                &mut *(&raw mut DECK_INDEX),
                &mut *(&raw mut LINKS),
            )
            .unwrap(),
        )
    };
    let destination = NestDestination::new(cage.directory(), &CLOSE);
    let supply = DeckPublication::new(RootSupply::new(funding.supply, &DECK_HOLDING), &DECK_CLOSE);
    let effects = unsafe { &mut *(&raw mut EFFECTS) };
    let (active, effects, reason) = nest
        .publish(destination, active, effects, &REJECT, supply, Fast)
        .err()
        .expect("closed source must return the real native ownership");
    assert_eq!(reason, nest::Error::Shut);
    assert_eq!(DECK_CLOSE.original(), Ok(None));
    assert_eq!(Context::current(), Some(current));

    let (custody, grant, _revoker, _published) = nest
        .publish(
            destination,
            active,
            effects,
            &SOURCE,
            DeckPublication::new(RootSupply::new(funding.supply, &DECK_HOLDING), &DECK_CLOSE),
            Fast,
        )
        .ok()
        .unwrap();
    let observation = custody.observe_deck(custody.context()).unwrap();
    assert_eq!(observation.root, Some(root_id));
    assert_eq!(observation.phase, nest::Phase::Living);
    assert_eq!(
        tree.allowance.balance().unwrap().occupied().get(),
        tree.charged
    );
    assert!(
        funding
            .allowances
            .iter()
            .all(|owner| owner.balance().unwrap().occupied().get() == PAGE)
    );

    static mut CUSTODY: MaybeUninit<private_stack::ResidentCustody> = MaybeUninit::uninit();
    let custody = unsafe { (&mut *(&raw mut CUSTODY)).write(custody) };
    (custody, grant)
}
