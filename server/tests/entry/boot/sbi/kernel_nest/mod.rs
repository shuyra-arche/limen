//! An admitted Major carries the real, funded successor through M1 and lets
//! the original installed-use owner publish it as the first Kernel Nest.
use core::{arch::asm, fmt::Write, mem::MaybeUninit, ptr};
use guest::Boot;
use metal_riscv64::mmu::boot::{DESCRIPTION, Image, STABLE, Tables};
use {
    limen_server::{
        basis::{
            cage::{CageOwner, CageStorage, ObjectRoots},
            mapping::{self, DeckPermit, NestClose},
            pend::HoldingAccess,
        },
        utils::{allocator::treaty::RegionDescription, sync::treaty::TurnMode::Fast},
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
#[path = "../../../../basis/pend/supply.rs"]
#[allow(dead_code)]
mod pend;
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
const EDGES: u64 = 0x8462_4000;
const DECKS: u64 = EDGES + 2 * PAGE;
const EARLY_TABLES: u64 = production::window_end();
const EARLY_TABLES_END: u64 = EARLY_TABLES + core::mem::size_of::<Tables>() as u64;

static mut EARLY: Tables = Tables::empty();
static HOME: CageStorage = CageStorage::new();
static mut ROOTS: ObjectRoots<3> = ObjectRoots::new();
static CLOSE: NestClose = NestClose::with_roots(unsafe { &mut *(&raw mut ROOTS) });
static mut RECORDS: pend::Storage<DeckPermit> = pend::Storage::new();

unsafe extern "C" {
    static limen_test_image_entry: u8;
    static limen_test_read_only: u8;
    static limen_test_writable: u8;
    static _limen_low_edge: u8;
}

type Funding = pend::Funding<DeckPermit>;

struct Handoff {
    entry: Option<BootEntry>,
    original: Context,
    description: RiscvMmu<'static>,
    terminal: Terminal,
    original_image: usize,
    tree: tables::Owner,
    standalone: Option<(CageOwner, Funding)>,
    stack: Option<private_stack::Funding>,
    successor: Option<boot::Successor<Machine, { tables::NODES }>>,
    first: Option<(production::runtime::Arguments, production::Funding)>,
    early_tables: Option<RegionDescription>,
}

use limen_server::entry::boot;
use metal::processor::treaty::InitialEntry;
pub(crate) struct Machine(
    metal::memory::mmu::internal::layout::Pages,
    RegionDescription,
    production::runtime::Direct,
);

unsafe impl boot::Platform<{ tables::NODES }> for Machine {
    unsafe fn reserve(boot: &Boot<'_>) -> (Self, boot::Geometry, boot::Memory<{ tables::NODES }>) {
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
        // No equal-address mapping of the delayed pool pages survives.
        let direct = extent(end, end + production::runtime::DIRECT_PAGES * PAGE);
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
        use metal::memory::mmu::{internal::layout::Mapping, treaty::Memory};
        static mut FIXED: MaybeUninit<[Mapping; 3]> = MaybeUninit::uninit();
        let segment = |first: u64, pages: u64, offset: u64, access| Mapping {
            virtual_pages: Pages::new(
                STABLE as u64 + first * PAGE,
                (STABLE as u64 + (first + pages) * PAGE).into(),
            )
            .unwrap(),
            physical: stable as u64 + offset * PAGE,
            access,
            memory: Memory::Normal,
        };
        let fixed = unsafe {
            (&mut *(&raw mut FIXED)).write([
                segment(0, 1, 0, LeafAccess::ReadExecute),
                segment(1, 1, 1, LeafAccess::ReadOnly),
                segment(3, STACK_PAGES, 2, LeafAccess::ReadWrite),
            ])
        };
        let geometry = unsafe {
            production::runtime::geometry(
                production::identities(boot),
                STABLE as u64 + production::runtime::SHARED_OFFSET,
                Pages::new(PAGE, 1 << 38).unwrap(),
                retained,
                // Full inherited Sv39 root branch, including vacant leaves.
                Pages::new(2 << 30, 3 << 30).unwrap(),
                Pages::new(end, direct.end().get().into()).unwrap(),
                Pages::new(private_stack::ARGUMENT_RAM, production::window_end().into()).unwrap(),
                fixed,
                &[],
            )
        };
        let protected = geometry.protected;

        let early = extent(EARLY_TABLES, EARLY_TABLES_END);
        let proof = retirement(boot, early);
        let mut scratch = [None];
        let region = boot
            .regions(ByteLength::new(PAGE), Some(&proof), &mut scratch)
            .unwrap()
            .entries()
            .next()
            .unwrap();
        assert_eq!(region.physical, early);
        let direct = production::direct(boot, end);
        let memory = tables::memory(
            boot,
            extent(window.start().get(), EARLY_TABLES),
            [region, direct.region],
        );
        (Self(protected, region, direct), geometry, memory)
    }
    unsafe fn install_minor(processor: usize) {
        production::install_minor(processor)
    }
    fn retire(departure: boot::Departure) {
        production::retire(departure)
    }
}

impl Machine {
    #[allow(dead_code)] // Standalone images enter check instead.
    pub(crate) fn enter(
        self,
        boot: &Boot<'_>,
        pages: boot::Tables<{ tables::NODES }>,
        successor: boot::Successor<Self, { tables::NODES }>,
        major: InitialEntry,
    ) -> ! {
        production::runtime::check(self.0);
        let tree = tables::Trees::from_pages(pages);
        let first = (
            production::runtime::prepare(
                tree.allowance,
                successor.cells(),
                private_stack::ARGUMENT_RAM,
                mapped,
            ),
            production::fund(boot, tree.allowance, self.2),
        );
        construct(
            boot,
            major,
            tree,
            None,
            Some(successor),
            Some(first),
            Some(self.1),
        )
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
    let end = if crate::PRIVATE_STACK_HANDOFF {
        private_stack::window_end()
    } else {
        DECKS + 2 * PAGE
    };
    let tree = tables::Trees::qualify(&boot, &[], extent(tables::range().start().get(), end));
    let funding =
        unsafe { (&mut *(&raw mut RECORDS)).fund(tree.allowance, extent(EDGES, DECKS), mapped) };
    construct(&boot, major, tree, Some((cage, funding)), None, None, None)
}

fn construct(
    boot: &Boot<'_>,
    major: InitialEntry,
    mut tree: tables::Trees,
    standalone: Option<(CageOwner, Funding)>,
    successor: Option<boot::Successor<Machine, { tables::NODES }>>,
    first: Option<(production::runtime::Arguments, production::Funding)>,
    early_tables: Option<RegionDescription>,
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
    let stack = crate::PRIVATE_STACK_HANDOFF.then(|| private_stack::fund(tree.allowance));
    tree.account_material();
    use metal::memory::mmu::{
        internal::layout::{Mapping, Pages},
        treaty::Memory,
    };
    let code = Mapping {
        virtual_pages: Pages::new(low_entry as u64, low_read_only as u128).unwrap(),
        physical: low_entry as u64,
        access: LeafAccess::ReadExecute,
        memory: Memory::Normal,
    };
    // Image text, rodata, up to three writable runs, the initial window,
    // the standalone continuation, the description and two aliases.
    let mut bridge = [code; 12];
    let mut count = 1;
    let mut add = |start: u64, end: u64, physical, access| {
        if start != end {
            bridge[count] = Mapping {
                virtual_pages: Pages::new(start, end.into()).unwrap(),
                physical,
                access,
                memory: Memory::Normal,
            };
            count += 1;
        }
    };
    add(
        low_read_only as u64,
        low_writable as u64,
        low_read_only as u64,
        LeafAccess::ReadOnly,
    );
    use limen_server::entry::boot::Occupant;
    let mut guards = [Occupant::MajorStack, Occupant::TrapStack].map(|kind| {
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
    guards.sort_unstable();
    let mut cursor = low_writable as u64;
    for guard in guards {
        if guard >= cursor && guard < stable as u64 {
            add(cursor, guard, cursor, LeafAccess::ReadWrite);
            cursor = guard + PAGE;
        }
    }
    add(cursor, stable as u64, cursor, LeafAccess::ReadWrite);
    let base = window.start().get();
    if crate::DISPATCHER_HANDOFF {
        add(
            base,
            private_stack::ARGUMENT_RAM,
            base,
            LeafAccess::ReadWrite,
        );
        add(
            production::window_end(),
            end,
            production::window_end(),
            LeafAccess::ReadWrite,
        );
    } else {
        add(base, end, base, LeafAccess::ReadWrite);
        let high = STABLE as u64;
        add(high, high + PAGE, stable as u64, LeafAccess::ReadExecute);
        add(
            high + PAGE,
            high + 2 * PAGE,
            stable as u64 + PAGE,
            LeafAccess::ReadOnly,
        );
        add(
            high + 3 * PAGE,
            high + (3 + STACK_PAGES) * PAGE,
            stable as u64 + 2 * PAGE,
            LeafAccess::ReadWrite,
        );
    }
    assert!(
        boot.dtb_memory()
            .unwrap()
            .ram()
            .any(|ram| ram.covers(dtb_pages))
    );
    let dtb_start = dtb_pages.start().get();
    add(
        dtb_start,
        dtb_pages.end().get(),
        dtb_start,
        LeafAccess::ReadOnly,
    );
    add(DTB_VA, DTB_VA + PAGE, dtb_start, LeafAccess::ReadOnly);
    add(
        ROOT_ONLY,
        ROOT_ONLY + PAGE,
        stable as u64 + PAGE,
        LeafAccess::ReadOnly,
    );
    let tree = tree.finish(&bridge[..count]);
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
            assert_eq!(
                region.physical.length().get(),
                core::mem::size_of::<Tables>() as u64
            );
            let storage = ptr::with_exposed_provenance_mut::<MaybeUninit<Tables>>(
                region.physical.start().get() as usize,
            );
            Tables::initialize(&mut *storage)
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
        standalone,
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
        standalone,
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
    let (custody, grant) = if let Some(successor) = successor.as_mut() {
        let custody = activate(successor, *description, original, current, tree);
        (custody, None)
    } else {
        let (cage, funding) = standalone.as_ref().unwrap();
        let (custody, grant) = publish_root(*description, original, current, tree, cage, funding);
        (custody, Some(grant))
    };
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
            tree.table_pages(),
            sp,
            vector,
            PRIVATE
        );
    }
    if let Some(stack) = stack.take() {
        let mapping = private_stack::check(tree, custody, stack, &standalone.as_ref().unwrap().0);
        assert_eq!(Context::current(), Some(current));
        private_stack::run(
            major,
            custody,
            mapping,
            grant.unwrap(),
            *terminal,
            current.bits(),
        );
    }
    if let Some(successor) = successor.take() {
        let pool = successor.decks();
        let (arguments, funding) = first.take().unwrap();
        let writer = private_stack::writer(arguments, tree, custody);
        let user = production::user_root(tree, custody, *description, pool, None);
        let partner = production::partner(tree, custody, *description, pool, user);
        let early_tables = tree.boot_tables(early_tables.take().unwrap());
        unsafe { production::retain(tree, *description, pool) };
        production::enter(
            successor,
            major,
            custody,
            current,
            user,
            partner,
            writer,
            (funding, early_tables),
        );
    }
    unsafe { witness::finish(current.bits(), header, expected, *original_image) }
}

#[inline(never)]
fn activate(
    successor: &mut boot::Successor<Machine, { tables::NODES }>,
    description: RiscvMmu<'static>,
    original: Context,
    current: Context,
    tree: &mut tables::Owner,
) -> &'static mut private_stack::ResidentCustody {
    let usage = bind_root(description, original, current, tree);
    let root = usage.root_id().unwrap();
    let custody = unsafe { successor.activate(usage) };
    assert_eq!(Context::current(), Some(current));
    let observed = custody.observe_deck(custody.deck()).unwrap();
    assert_eq!(observed.root, Some(root));
    assert_eq!(observed.phase, mapping::Phase::Living);
    assert_eq!(
        tree.allowance.balance().unwrap().occupied().get(),
        tree.charged
    );
    custody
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
    let root_id = tree.retained.as_ref().unwrap().id();
    let mut active = Some(bind_root(description, original, current, tree));
    static mut STORAGE: boot::KernelStorage<2, 2, 2, 2> = boot::KernelStorage::new();
    static mut ROOT: MaybeUninit<boot::KernelRoot> = MaybeUninit::uninit();
    use limen_server::cross::custody::internal::Source;
    static CLOSED: mapping::Qualification = mapping::Qualification::new();
    static REJECT: Source = Source::new(&CLOSED);
    static QUALIFICATION: mapping::Qualification = mapping::Qualification::new();
    static SOURCE: Source = Source::new(&QUALIFICATION);
    CLOSED.close().unwrap();
    let mut candidate = unsafe { (&mut *(&raw mut STORAGE)).prepare(&CLOSE) }.unwrap();

    assert!(matches!(
        candidate.publish(&mut active, &REJECT, cage, funding.pend, Fast),
        Err(mapping::Error::Shut)
    ));
    assert!(active.is_some());
    let installed = candidate
        .publish(&mut active, &SOURCE, cage, funding.pend, Fast)
        .ok()
        .unwrap();
    let installed = unsafe { (&mut *(&raw mut ROOT)).write(installed) };
    let custody = &mut installed.custody;
    assert_eq!(Context::current(), Some(current));
    let observation = custody.observe_deck(custody.deck()).unwrap();
    assert_eq!(observation.root, Some(root_id));
    assert_eq!(observation.phase, mapping::Phase::Living);
    assert_eq!(
        tree.allowance.balance().unwrap().occupied().get(),
        tree.charged
    );
    (custody, installed.permit)
}

/// End the native binding frame before the independent publication Turn.
#[inline(never)]
fn bind_root(
    description: RiscvMmu<'static>,
    original: Context,
    current: Context,
    tree: &mut tables::Owner,
) -> metal::memory::mmu::internal::Usage<
    'static,
    'static,
    limen_server::basis::material::table::CellPage,
> {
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

    let active = unsafe { root.bind(local, Fast) }.ok().unwrap();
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
        return active;
    }
    let mut active = active;
    unsafe { active.install() }.unwrap();
    assert_eq!(Context::current(), Some(current));
    let (active, _) = active
        .detach(Fast)
        .err()
        .expect("live native use keeps the original root");
    active
}
