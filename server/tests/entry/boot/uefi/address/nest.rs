//! The UEFI Major's stable image is retained by a real allocated Runtime Nest.
use core::{fmt::Write, mem::MaybeUninit};
use guest::Boot;
#[cfg(target_arch = "aarch64")]
use metal_aarch64::mmu::format::Descriptors;
#[cfg(target_arch = "x86_64")]
use metal_x86_64::mmu::format::Descriptors;
use {
    limen_server::{
        basis::{
            cage::{CageOwner, CageStorage, ObjectRoots},
            mapping::{
                self, DeckClose, DeckPermit, DeckPublication, DeckStorage, LinkStorage,
                MemoStorage, NestClose, NestDestination, NestStorage, SpanStorage, ViewStorage,
            },
            material::table::CellPage,
            pend::{HoldingSlot, RootSupply},
        },
        cross::custody::internal::{Effects, Source},
        entry::boot::{Condition, Retirement},
        utils::sync::treaty::TurnMode::Fast,
    },
    metal::{
        boot::treaty,
        memory::mmu::{
            internal::{QualifiedRoot, Usage, map_leaf, read_private},
            table::TableProgress,
            treaty::{LeafAccess, LocalContext, Memory},
        },
    },
};
use {
    limen_treaty::model::{NestAddress, NestRange},
    metal::model::{InternalAddress, PhysicalAddress, PhysicalRange},
};

use super::{HandoffImage, PAGE, READ, ROOT_ONLY, native};

#[path = "../../material/memory.rs"]
mod memory;
#[path = "../../../../basis/pend/supply.rs"]
#[allow(dead_code)] // The fixture never withdraws its installed Nest.
mod pend;
#[path = "../../../../metal/memory/mmu/internal/owned.rs"]
#[allow(dead_code)] // Retirement of the installed tree stays outside this witness.
mod tables;
#[path = "../../material/window.rs"]
mod window;

#[cfg(target_arch = "aarch64")]
#[path = "lower.rs"]
pub(super) mod lower;
#[cfg(target_arch = "aarch64")]
const RUN_LOWER: bool = crate::LOWER_HANDOFF;
#[cfg(target_arch = "x86_64")]
const RUN_LOWER: bool = false;

#[path = "private_stack/mod.rs"]
mod private_stack;
#[cfg(target_arch = "x86_64")]
#[path = "round_trip.rs"]
pub(super) mod round_trip;

const RUN_UNIT: bool = crate::PRIVATE_STACK_HANDOFF;
#[cfg(target_arch = "x86_64")]
const ROUND_TRIP: bool = crate::ROOT_ROUND_TRIP;
#[cfg(target_arch = "aarch64")]
const ROUND_TRIP: bool = false;

static WINDOW: window::Window<{ tables::PAGES + if RUN_UNIT || RUN_LOWER { 8 } else { 0 } }> =
    window::Window::new();
static HOME: CageStorage = CageStorage::new();
static mut ROOTS: ObjectRoots<3> = ObjectRoots::new();
static CLOSE: NestClose = NestClose::with_roots(unsafe { &mut *(&raw mut ROOTS) });
static QUALIFICATION: mapping::Qualification = mapping::Qualification::new();
static CLOSED: mapping::Qualification = mapping::Qualification::new();
static SOURCE: Source = Source::new(&QUALIFICATION);
static REJECT: Source = Source::new(&CLOSED);
static DECK_CLOSE: DeckClose = DeckClose::new();
static DECK_HOLDING: HoldingSlot<DeckPermit> = HoldingSlot::new();
static mut RECORDS: pend::Storage<DeckPermit> = pend::Storage::new();
static mut EFFECTS: Effects<1> = Effects::new();
static mut SPANS: SpanStorage<1> = SpanStorage::new();
static mut MAPS: MemoStorage<1> = MemoStorage::new();
static mut VIEWS: ViewStorage<1> = ViewStorage::new();
static mut DECKS: DeckStorage<1> = DeckStorage::new();
static mut LINKS: LinkStorage<1> = LinkStorage::new();
static mut NEST: MaybeUninit<NestStorage> = MaybeUninit::uninit();

// Slot zero on x86 remains under the borrowed early branch. A separate
// lower slot belongs to the formal Nest; do not issue rights into the borrow.
#[cfg(target_arch = "x86_64")]
pub(super) const PRIVATE: usize = 1 << 39;
#[cfg(target_arch = "aarch64")]
pub(super) const PRIVATE: usize = 0x400000;

pub(super) fn reserve() -> Result<(), uefi::Status> {
    WINDOW.prepare()
}

pub(super) fn inspect(boot: &Boot<'_>) -> PhysicalRange {
    WINDOW.inspect(boot)
}

#[cfg(target_arch = "aarch64")]
pub(super) struct UnitStartup {
    pub(super) startup: uefi_fixture::Startup,
    pub(super) major: metal::processor::treaty::InitialEntry,
    pub(super) terminal: metal::processor::treaty::Terminal,
}

#[cfg(target_arch = "aarch64")]
pub(super) enum PeerStartup {
    Native(uefi_fixture::Startup),
    Unit(UnitStartup),
}

pub(super) struct Plan {
    processor: usize,
    #[cfg(target_arch = "aarch64")]
    pub(super) startup: Option<PeerStartup>,
    runtime: Option<(
        metal::processor::treaty::InitialEntry,
        metal::processor::treaty::Terminal,
    )>,
    window: PhysicalRange,
    #[cfg(target_arch = "x86_64")]
    format: native::Format,
    tree: tables::Tree,
    funding: pend::Funding<DeckPermit>,
    cage: CageOwner,
    image: HandoffImage,
    lower: usize,
    upper: usize,
    formal: usize,
}

pub(super) fn prepare(
    boot: &mut Boot<'_>,
    window: PhysicalRange,
    format: native::Format,
    image: HandoffImage,
    lower: usize,
    upper: usize,
) -> Plan {
    let mut evidence = Retirement::new(window);
    // Window inspected the actual final map, original writable translation
    // and exclusions. The original firmware no longer uses these pages, and
    // the fixture has started neither a peer nor any DMA requester.
    unsafe {
        evidence.record(Condition::NoEarlyBorrow);
        evidence.record(Condition::TranslationRetired);
        evidence.record(Condition::DevicesIsolated);
    }
    let internal = native::internal(format);
    let mut tree = unsafe {
        tables::Tree::prepare(
            boot,
            window,
            &evidence,
            internal,
            if RUN_UNIT && RUN_LOWER {
                14
            } else if RUN_UNIT {
                11
            } else if RUN_LOWER {
                14
            } else if ROUND_TRIP {
                7
            } else {
                3
            },
        )
    };
    let [leaf, _, _, root] = tree.nodes;
    for (va, pa, access) in
        image
            .pages()
            .into_iter()
            .chain([(ROOT_ONLY, image.base + PAGE, LeafAccess::ReadOnly)])
    {
        let index = format.index(InternalAddress::new(va as u64), 0).unwrap();
        let physical = PhysicalAddress::new(pa as u64);
        let entry = format
            .leaf(
                physical,
                0,
                metal::memory::mmu::treaty::Privilege::Kernel,
                access,
                Memory::Normal,
            )
            .unwrap();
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
        assert_eq!(read_private(leaf.store, leaf.id, index, Fast), Ok(entry));
    }
    #[cfg(target_arch = "x86_64")]
    if ROUND_TRIP {
        round_trip::prepare_stack(leaf, format, image);
    }
    #[cfg(target_arch = "aarch64")]
    if RUN_LOWER && !RUN_UNIT {
        lower::round_trip::map_upper_stack(leaf, format, image);
    }
    tree.link([1, 2, 3].map(|level| {
        format
            .index(InternalAddress::new(native::HIGH as u64), level)
            .unwrap()
    }));
    let formal = root.store.material(root.id).unwrap().1.start().get() as usize;
    assert_ne!(formal, upper);

    let fixed = tree.allowance.balance().unwrap();
    let start = window.start().get() + (6 * PAGE) as u64;
    let unused =
        unsafe { tree.prepare_node(internal, 3, memory::extent(start, start + PAGE as u64)) };
    let never = unsafe { QualifiedRoot::prepare(unused.store, unused.id, Fast) }.unwrap();
    let mut retire = never.begin_retirement(Fast).ok().unwrap();
    while retire.advance(Fast).unwrap() != TableProgress::Complete {}
    assert_eq!(tree.allowance.balance(), Ok(fixed));

    #[cfg(target_arch = "x86_64")]
    if ROUND_TRIP {
        round_trip::prepare(&mut tree, format, window, image);
    }

    let funding = unsafe {
        (&mut *(&raw mut RECORDS)).fund(
            tree.allowance,
            memory::extent(start + PAGE as u64, start + (3 * PAGE) as u64),
            memory::mapped,
        )
    };
    assert_eq!(
        tree.allowance.balance().unwrap().occupied().get(),
        ((6 + 4 * usize::from(ROUND_TRIP)) * PAGE) as u64
    );

    let seed = boot
        .take_root_cage_seed()
        .expect("original Boot Cage source");
    assert!(boot.take_root_cage_seed().is_none());
    let cage = seed.publish(&HOME).ok().unwrap();
    CLOSED.close().unwrap();
    Plan {
        processor: boot.processor(),
        #[cfg(target_arch = "aarch64")]
        startup: None,
        runtime: RUN_UNIT.then(|| {
            (
                boot.take_major().expect("original UEFI Major"),
                boot.terminal(),
            )
        }),
        window,
        #[cfg(target_arch = "x86_64")]
        format,
        tree,
        funding,
        cage,
        image,
        lower,
        upper,
        formal,
    }
}

pub(super) unsafe extern "C" fn replace(plan: *mut Plan) -> ! {
    // The high witness returned to the exact originally admitted low stack
    // and vector before invoking Rust. The temporary high material is still
    // held; on Arm it is not used while the upper walk is disabled.
    let plan = unsafe { &mut *plan };
    let (custody, _permit) = publish(plan);
    #[cfg(target_arch = "x86_64")]
    {
        let available = NestRange::new(
            NestAddress::new(PRIVATE as u64),
            NestAddress::new((PRIVATE + PAGE) as u64),
        )
        .unwrap();
        if !RUN_UNIT {
            custody
                .reserve_span(available)
                .expect("owned private VA in a separate lower slot");
        }
        let borrowed = NestRange::new(
            NestAddress::new(0x400000),
            NestAddress::new(0x400000 + PAGE as u64),
        )
        .unwrap();
        assert!(custody.reserve_span(borrowed).is_err());
    }
    #[cfg(target_arch = "aarch64")]
    // The owned upper Deck does not own TTBR0 or any part of its interval.
    assert!(
        custody
            .reserve_span(
                NestRange::new(
                    NestAddress::new(PRIVATE as u64),
                    NestAddress::new((PRIVATE + PAGE) as u64)
                )
                .unwrap()
            )
            .is_err()
    );
    assert!(
        custody
            .reserve_span(
                NestRange::new(
                    NestAddress::new(READ as u64),
                    NestAddress::new((READ + PAGE) as u64)
                )
                .unwrap()
            )
            .is_err()
    );
    assert_eq!(
        plan.tree.allowance.balance().unwrap().occupied().get(),
        (6 * PAGE) as u64
    );
    core::hint::black_box(&custody);

    if let Some(mut console) = treaty::console() {
        let _ = writeln!(
            console,
            "M2 UEFI old={:#x}/{:#x} formal={:#x} table-pages=4 metadata-pages=2 stable={:#x}",
            plan.lower,
            plan.upper,
            plan.formal,
            native::HIGH
        );
    }
    #[cfg(target_arch = "x86_64")]
    if let Some((major, terminal)) = plan.runtime.take() {
        let mapping = private_stack::map(
            custody,
            &mut plan.tree,
            plan.window,
            plan.format,
            &plan.cage,
            9,
        );
        native::check_owned(plan.lower, plan.formal);
        assert_eq!(
            unsafe {
                core::ptr::with_exposed_provenance::<u64>(plan.image.description).read_volatile()
            },
            plan.image.expected
        );
        private_stack::run(
            major,
            custody,
            mapping,
            _permit,
            terminal,
            plan.formal as u64,
        );
    }
    #[cfg(target_arch = "aarch64")]
    if RUN_LOWER {
        lower::adopt(plan, custody);
    }
    unsafe { native::resume(plan.lower, plan.formal, plan.image) }
}

// Keep the temporary formal-root publication material off the stack
// during the independent Cell and View admission.
#[inline(never)]
fn publish(
    plan: &Plan,
) -> (
    &'static mut limen_server::cross::custody::internal::Custody<'static, 'static>,
    limen_server::basis::pend::HoldingAccess<DeckPermit>,
) {
    let root = plan.tree.nodes[3];
    static mut CONTROL: MaybeUninit<LocalContext<'static>> = MaybeUninit::uninit();
    let control = unsafe {
        (&mut *(&raw mut CONTROL)).write(native::admit_owned(
            plan.processor,
            plan.lower,
            plan.upper,
        ))
    };
    assert_eq!(
        control.current().unwrap().root(),
        Some(PhysicalAddress::new(plan.upper as u64))
    );
    let mut active = bind(plan, control);
    unsafe { active.install() }.expect("confirmed formal root");
    native::check_owned(plan.lower, plan.formal);
    #[cfg(target_arch = "x86_64")]
    if ROUND_TRIP {
        round_trip::check(&mut active, &plan.tree, plan.formal);
    }
    let (active, _) = active
        .detach(Fast)
        .err()
        .expect("live root cannot refund its pages");

    let nest = unsafe {
        (&mut *(&raw mut NEST)).write(
            NestStorage::new(
                &mut *(&raw mut SPANS),
                &mut *(&raw mut MAPS),
                &mut *(&raw mut VIEWS),
                &mut *(&raw mut DECKS),
                &mut *(&raw mut LINKS),
            )
            .unwrap(),
        )
    };
    let destination = NestDestination::new(plan.cage.directory(), &CLOSE);
    let effects = unsafe { &mut *(&raw mut EFFECTS) };
    let publication = || {
        DeckPublication::new(
            RootSupply::new(plan.funding.pend, &DECK_HOLDING),
            &DECK_CLOSE,
        )
    };
    let (active, effects, error) = nest
        .publish(destination, active, effects, &REJECT, publication(), Fast)
        .err()
        .expect("a closed new owner must return the original Native Use");
    assert_eq!(error, mapping::Error::Shut);
    assert_eq!(DECK_CLOSE.original(), Ok(None));
    native::check_owned(plan.lower, plan.formal);
    let (custody, permit, _revoker, _object) = nest
        .publish(destination, active, effects, &SOURCE, publication(), Fast)
        .ok()
        .unwrap();
    let observation = custody.observe_deck(custody.deck()).unwrap();
    assert_eq!(observation.root, Some(root.id));
    assert_eq!(observation.phase, mapping::Phase::Living);

    static mut CUSTODY: MaybeUninit<
        limen_server::cross::custody::internal::Custody<'static, 'static>,
    > = MaybeUninit::uninit();
    (unsafe { (&mut *(&raw mut CUSTODY)).write(custody) }, permit)
}

fn bind<'c>(plan: &Plan, control: &'c mut LocalContext<'static>) -> Usage<'c, 'static, CellPage> {
    let root = plan.tree.nodes[3];
    #[cfg(target_arch = "x86_64")]
    {
        let old =
            core::ptr::NonNull::new(core::ptr::with_exposed_provenance_mut(plan.upper)).unwrap();
        // The exact M1 lower branch is retained by its original arena. It
        // still maps the low image, its exceptional path and the typed RAM.
        unsafe { Usage::prepare_shared(root.store, root.id, control, old, 0, Fast) }
            .expect("original low branch and owned high tree")
    }
    #[cfg(target_arch = "aarch64")]
    {
        // TTBR0 is independent and supplies the entire temporary low splice.
        unsafe { Usage::prepare(root.store, root.id, control, Fast) }
            .expect("owned upper tree and retained original boot controls")
    }
}
