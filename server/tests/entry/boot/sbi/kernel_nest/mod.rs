//! An admitted Major carries the real, funded successor through M1 and lets
//! the original installed-use owner publish it as the first Kernel Nest.
use core::{arch::asm, fmt::Write, mem::MaybeUninit, ptr};
use guest::Boot;
use limen_server::{
    basis::{
        cage::{CageOwner, CageStorage, ObjectRoots},
        nest::{
            self, DeckClose, DeckPermit, DeckPublication, DeckStorage, LinkStorage, MemoStorage,
            Nest, NestClose, NestDestination, SpanStorage, ViewStorage,
        },
        pend::{EdgeMaterial, HoldingAccess, HoldingSlot, Pend, PendPool, RootSupply},
    },
    cross::custody::internal::{Effects, Source},
    metal::{
        memory::{
            allocator::treaty::{
                Allowance,
                pool::{GroupReceipt, GroupSlot, Pool, Stable},
            },
            mmu::{
                internal::riscv64::{
                    context::Context,
                    description::RiscvMmu,
                    installation::{admit_boot_successor, admit_context},
                },
                treaty::{LeafAccess, LocalContext, SwitchError},
            },
        },
        platform::boot::treaty::{
            self,
            address::{DESCRIPTION, Image, STABLE, Tables},
        },
        platform::description::treaty::devicetree::DeviceTree,
        processor::treaty::{BootEntry, RiscvCpus, Terminal},
        sync::treaty::TurnMode::Fast,
    },
};
use limen_treaty::model::{NestAddress, NestRange};

#[path = "../../material/memory.rs"]
mod memory;
#[path = "../../material/pool.rs"]
mod pool;
use memory::{extent, mapped, retirement};
mod private_stack;
mod tables;
mod witness;

const PAGE: u64 = 4096;
const STACK_PAGES: u64 = 16;
const DTB_VA: u64 = DESCRIPTION as u64;
const ROOT_ONLY: u64 = DTB_VA + PAGE;
const PRIVATE: u64 = 0x0040_0000;
const EDGES: u64 = 0x8462_0000;
const DECKS: u64 = EDGES + 2 * PAGE;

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
}

pub(super) fn check(mut boot: Boot<'_>) -> ! {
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

    let end = if crate::PRIVATE_STACK_HANDOFF {
        private_stack::window_end()
    } else {
        DECKS + 2 * PAGE
    };
    let window = extent(tables::range().start().get(), end);
    let _scope = retirement(&boot, window);
    let mut tree = tables::Trees::qualify(&boot);
    let funding = fund(&boot);
    let stack = crate::PRIVATE_STACK_HANDOFF.then(|| private_stack::fund(&boot));
    let seed = boot.take_root_cage_seed().expect("actual Boot Cage source");
    assert!(boot.take_root_cage_seed().is_none());
    let cage = seed.publish(&HOME).ok().unwrap();
    CLOSED.close().unwrap();

    tree.identity(
        extent(low_entry as u64, low_read_only as u64),
        LeafAccess::ReadExecute,
    );
    tree.identity(
        extent(low_read_only as u64, low_writable as u64),
        LeafAccess::ReadOnly,
    );
    tree.identity(
        extent(low_writable as u64, stable as u64),
        LeafAccess::ReadWrite,
    );
    // The authority keeps only this qualified boot window (not all RAM)
    // usable while the original allocator and table views remain borrowed.
    tree.identity(window, LeafAccess::ReadWrite);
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
    let dtb_pages = extent(
        (description.start as u64) & !(PAGE - 1),
        (description.end as u64 + PAGE - 1) & !(PAGE - 1),
    );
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
    let tree = tree.finish();
    let image_layout = Image {
        low_entry,
        low_read_only,
        low_writable,
        stable_load: stable,
        stable_entry: STABLE,
        stable_vector: STABLE + 0x100,
    };
    let tables = unsafe { &mut *(&raw mut EARLY) };
    let prepared = unsafe {
        image_layout.prepare_with_ram(image, description, boot_stack, Some(window), tables)
    }
    .expect("bounded early transition");
    let original = prepared.context();
    let major = boot.take_major().expect("actual native Major");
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
    };
    assert_eq!(Context::current(), Some(Context::BARE));
    let result = unsafe {
        prepared.enter(
            header,
            [adopt as *const () as usize, (&raw mut handoff).addr()],
        )
    };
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
    if stack.is_none() {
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
    if crate::DISPATCHER_HANDOFF {
        enter_dispatcher(major, custody.execution_binding(), current);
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

// This slice establishes and attaches one real resident dispatcher after M2.
// It neither starts a Unit nor substitutes its unused resident stack supply
// for the subsequent ordinary privately mapped Unit stack witness.
#[inline(never)]
fn enter_dispatcher(
    major: limen_server::metal::processor::treaty::Major,
    binding: limen_server::cross::custody::internal::Binding,
    original: Context,
) -> ! {
    use limen_server::{
        basis::{
            room::{Admissions, Occupancy, Participants, Room},
            unit::{KernelProfile, Stacks, UnitRecord},
        },
        cross::{
            continuation::KernelBinding,
            participation::{
                self,
                establishment::{EstablishError, establish_in, establish_with_stacks},
            },
        },
        metal::processor::treaty::{DispatchSet, Dispatchers, RuntimeEntry},
    };
    static mut STACKS: Stacks<1> = Stacks::new();
    static mut UNITS: [UnitRecord<KernelBinding>; 1] = [UnitRecord::EMPTY];
    static mut ADMISSIONS: Admissions<1> = Admissions::new();
    static mut PARTICIPANTS: Participants<1> = Participants::new();
    static mut DISPATCH: Dispatchers<Occupancy, 1> = Dispatchers::new();
    static mut ROOM: MaybeUninit<Room> = MaybeUninit::uninit();
    static mut SET: MaybeUninit<DispatchSet<Occupancy>> = MaybeUninit::uninit();
    static mut ENTRY: MaybeUninit<RuntimeEntry<Attached>> = MaybeUninit::uninit();

    struct Attached {
        room: &'static Room,
        set: &'static DispatchSet<Occupancy>,
        binding: limen_server::cross::custody::internal::Binding,
        original: Context,
    }
    fn schedule(attached: &'static Attached) -> ! {
        assert_eq!(Context::current(), Some(attached.original));
        let stack = attached.set.resident_stack_range().unwrap();
        let sp: usize;
        unsafe { asm!("mv {}, sp", out(reg) sp, options(nostack, nomem)) };
        assert!(stack.contains(&sp) && sp < STABLE);
        assert_eq!(
            participation::attach(attached.room, attached.set),
            Err(participation::Error::Unsupported)
        );
        participation::attach_in(attached.room, attached.set, attached.binding).unwrap();
        assert_eq!(attached.set.pending_leave(), Ok(None));
        if let Some(mut console) = treaty::console() {
            let _ = writeln!(
                console,
                "M3 RV64 dispatcher: native={:#x} resident-sp={:#x} attached=1 unit-started=0",
                attached.original.bits(),
                sp
            );
        }
        guest::finish()
    }

    let original_setup = establish_with_stacks(
        major,
        KernelProfile::Context,
        unsafe { &mut *(&raw mut STACKS) },
        unsafe { &mut *(&raw mut UNITS) },
        unsafe { &mut *(&raw mut ADMISSIONS) },
        unsafe { &mut *(&raw mut PARTICIPANTS) },
        unsafe { &mut *(&raw mut DISPATCH) },
    );
    let failure = original_setup
        .err()
        .expect("the old entry path must not accept the paged root");
    assert_eq!(failure.reason, EstablishError::Unsupported);
    let (_units, room, set) = establish_in(
        failure.major,
        binding,
        failure.stacks,
        failure.records,
        failure.admissions,
        failure.participants,
        failure.dispatchers,
    )
    .map_err(|failure| failure.reason)
    .unwrap();
    let room = unsafe { (&mut *(&raw mut ROOM)).write(room) };
    let set = unsafe { (&mut *(&raw mut SET)).write(set) };
    let entry = unsafe {
        (&mut *(&raw mut ENTRY)).write(RuntimeEntry::new(
            schedule,
            Attached {
                room,
                set,
                binding,
                original,
            },
        ))
    };
    assert!(matches!(
        unsafe { set.run(entry) },
        Err(limen_server::metal::processor::treaty::DispatchError::Unsupported)
    ));
    unsafe { participation::run_in(set, binding, entry) }.unwrap()
}
