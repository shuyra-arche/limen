//! One paid remote Kernel Unit across a pair of real x86 roots.
use core::{
    arch::asm,
    mem::MaybeUninit,
    ptr::{self, NonNull},
    sync::atomic::{
        AtomicUsize,
        Ordering::{Acquire, Release},
    },
};
use limen_server::{
    basis::{
        cage::{CageStorage, ObjectRoots},
        cell::table::CellPage,
        nest::{
            self, DeckClose, DeckPermit, DeckPublication, DeckStorage, LinkStorage, MemoStorage,
            Nest, NestClose, NestDestination, SpanStorage, ViewStorage,
        },
        pend::{HoldingAccess, HoldingSlot, RootSupply},
        room::{Admissions, Occupancy, Participants},
        unit::{End, Stacks, UnitRecord},
    },
    cross::{
        admission,
        continuation::{Current, KernelBinding, UnitPool, ending},
        custody::internal::{Binding, Custody, Effects, SharedAssociations, SharedPeers, Source},
        founding::create_with_context_permit,
        occupancy::{self, leave, peer},
        participation::{self, establishment::establish_in},
    },
    entry::boot::{Boot, Condition, Retirement},
    metal::{
        memory::mmu::{
            internal::{
                InternalFormat, Peer, Usage, map_leaf,
                x86_64::{context::Controls, format::Format, installation::admit_root},
            },
            treaty::{LeafAccess, LocalContext, Memory},
        },
        platform::boot::treaty,
        processor::treaty::{
            DispatchSet, Dispatchers, LocalStorage, Minor, RuntimeEntry, Stack, Terminal,
        },
        sync::treaty::{Supply, TurnLock, TurnMode::Fast},
    },
};
use limen_treaty::model::{InternalAddress, PhysicalAddress};

#[path = "../material/memory.rs"]
mod memory;
#[path = "../../../basis/pend/supply.rs"]
#[allow(dead_code)]
mod pend;
#[path = "../../../metal/memory/mmu/internal/owned.rs"]
#[allow(dead_code)]
mod tables;
#[path = "../material/window.rs"]
mod window;

const PAGE: usize = 4096;
const BYTES: usize = 96 * 1024;
const HIGH: usize = 0xffff_8000_0000_0000;
const BASE: usize = HIGH + PAGE;
const MARK: usize = BASE + BYTES;
const FRAME_WORD: u64 = 0x935f_74d2_10b3_9626;
const VALUE: u64 = 0x31fd_7394_a24c_5e68;

#[repr(C, align(4096))]
struct DispatcherStack(Stack<BYTES>);
#[repr(C, align(4096))]
struct Word([u64; 512]);
static WITNESS: Word = Word([VALUE; 512]);
static mut STACK: DispatcherStack = DispatcherStack(Stack::new());
static MINOR_STACK: Stack<{ 96 * 1024 }> = Stack::new();
static MINOR_LOCAL: LocalStorage<22> = LocalStorage::new(Supply::new());
static MINOR: Minor = Minor::new(&MINOR_STACK, &MINOR_LOCAL);
static WINDOW: window::Window<{ tables::PAGES }> = window::Window::new();

static HOME: CageStorage = CageStorage::new();
static mut ROOTS: ObjectRoots<3> = ObjectRoots::new();
static CLOSE: NestClose = NestClose::with_roots(unsafe { &mut *(&raw mut ROOTS) });
static QUALIFICATION: nest::Qualification = nest::Qualification::new();
static SOURCE: Source = Source::new(&QUALIFICATION);
static DECK_CLOSE: DeckClose = DeckClose::new();
static HOLDING: HoldingSlot<DeckPermit> = HoldingSlot::new();
static mut PEND: pend::Storage<DeckPermit> = pend::Storage::new();
static mut EFFECTS: Effects<1> = Effects::new();
static mut SPANS: SpanStorage<1> = SpanStorage::new();
static mut MAPS: MemoStorage<1> = MemoStorage::new();
static mut VIEWS: ViewStorage<1> = ViewStorage::new();
static mut DECKS: DeckStorage<1> = DeckStorage::new();
static mut LINKS: LinkStorage<2> = LinkStorage::new();
static mut MEMBERS: nest::MemberStorage<1> = nest::MemberStorage::new();
static mut NEST: MaybeUninit<Nest> = MaybeUninit::uninit();
static mut PAID: SharedPeers<1> = SharedPeers::new();
static mut FOUNDING: MaybeUninit<Peer> = MaybeUninit::uninit();
static mut FIRST: MaybeUninit<Peer> = MaybeUninit::uninit();
static mut RESUME: MaybeUninit<Peer> = MaybeUninit::uninit();

const CLIENT_BYTES: usize = 32 * 1024;
static mut CLIENT: Stack<CLIENT_BYTES> = Stack::new();
static CLIENT_BASE: AtomicUsize = AtomicUsize::new(0);
static mut STACKS: Stacks<1> = Stacks::new();
static mut RECORDS: [UnitRecord<KernelBinding>; 1] = [const { UnitRecord::EMPTY }; 1];
static mut ADMISSIONS: Admissions<1> = Admissions::new();
static mut PARTICIPANTS: Participants<2> = Participants::new();
static mut DISPATCHERS: Dispatchers<Occupancy, 2> = Dispatchers::new();
static mut EXECUTION: MaybeUninit<Execution> = MaybeUninit::uninit();
static mut MAJOR_CONTROL: MaybeUninit<LocalContext<'static>> = MaybeUninit::uninit();
static mut MINOR_CONTROL: MaybeUninit<LocalContext<'static>> = MaybeUninit::uninit();
static mut KERNEL: MaybeUninit<Usage<'static, 'static, CellPage>> = MaybeUninit::uninit();
static ENTRY: RuntimeEntry<()> = RuntimeEntry::new(dispatch, ());
static INPUT: TurnLock<Option<Input>> = TurnLock::new(None);
static OFFER: TurnLock<Option<&'static Peer>> = TurnLock::new(None);
static STEP: AtomicUsize = AtomicUsize::new(0);
static RUNS: AtomicUsize = AtomicUsize::new(0);
static FRAME: AtomicUsize = AtomicUsize::new(0);
static TARGET: AtomicUsize = AtomicUsize::new(0);

struct Execution {
    units: UnitPool,
    room: limen_server::basis::room::Room,
    set: DispatchSet<Occupancy>,
    terminal: Terminal,
}
struct Input {
    kernel: tables::Node,
    binding: Binding,
    permit: HoldingAccess<DeckPermit>,
    founding: &'static Peer,
}

pub fn reserve() -> Result<(), uefi::Status> {
    uefi_fixture::q35::prepare_minor()?;
    WINDOW.prepare()
}

fn wait(mut ready: impl FnMut() -> bool) {
    for _ in 0..100_000_000 {
        if ready() {
            return;
        }
        core::hint::spin_loop();
    }
    panic!("peer unit witness did not advance");
}

fn take<T>(slot: &TurnLock<Option<T>>) -> T {
    let mut value = None;
    wait(|| {
        value = slot.acquire(Option::take).unwrap();
        value.is_some()
    });
    value.unwrap()
}

fn phys(address: usize) -> PhysicalAddress {
    PhysicalAddress::new(address as u64)
}

fn map_stack(leaf: tables::Node, format: Format, mark: bool) {
    let data = (&raw mut STACK).addr();
    assert_eq!(data % PAGE, 0);
    let map = |va: usize, pa: usize, access| {
        unsafe {
            map_leaf(
                leaf.store,
                leaf.id,
                format.index(InternalAddress::new(va as u64), 0).unwrap(),
                phys(pa),
                access,
                Memory::Normal,
                Fast,
            )
        }
        .unwrap()
    };
    for offset in (0..BYTES).step_by(PAGE) {
        map(BASE + offset, data + offset, LeafAccess::ReadWrite);
    }
    if mark {
        map(MARK, (&raw const WITNESS).addr(), LeafAccess::ReadOnly);
    }
}

fn offer(owner: &mut Custody<'_, '_>, slot: &'static mut MaybeUninit<Peer>) -> &'static Peer {
    let mut scratch = SharedAssociations::<2>::new();
    let plan = owner.prepare_shared_offer::<0, 1, _>(&mut scratch).unwrap();
    unsafe { owner.share_installed_context::<0, 1, 3>(plan, uefi_fixture::target(), slot) }.unwrap()
}

pub fn check(mut boot: Boot<'_>) -> ! {
    {
        let view = uefi_fixture::check_handoff(&boot, Some(&MINOR));
        let mut startup = uefi_fixture::inspect(&boot, &view);
        unsafe { MINOR.start(uefi_fixture::target(), minor, 0, &mut startup) }.unwrap();
    }
    let range = WINDOW.inspect(&boot);
    let mut evidence = Retirement::new(range);
    unsafe {
        evidence.record(Condition::NoEarlyBorrow);
        evidence.record(Condition::TranslationRetired);
        evidence.record(Condition::DevicesIsolated);
    }
    let (control, format) = unsafe { admit_root(boot.processor()) }.unwrap();
    let original = unsafe { Controls::current() };
    let control = unsafe { (&mut *(&raw mut MAJOR_CONTROL)).write(control) };
    let format_kind = InternalFormat::X86_64(format);
    let mut tree = unsafe { tables::Tree::prepare(&boot, range, &evidence, format_kind, 6) };
    let high = InternalAddress::new(HIGH as u64);
    let indices = [1, 2, 3].map(|level| format.index(high, level).unwrap());
    map_stack(tree.nodes[0], format, true);
    tree.link(indices);
    let extent = |index: usize, count: usize| {
        let base = range.start().get() + (index * PAGE) as u64;
        memory::extent(base, base + (count * PAGE) as u64)
    };
    let other = core::array::from_fn::<_, 4, _>(|level| unsafe {
        tree.prepare_node(format_kind, level, extent(6 + level, 1))
    });
    map_stack(other[0], format, false);
    for (level, index) in indices.into_iter().enumerate() {
        let parent = other[level + 1];
        let child = other[level];
        parent
            .store
            .link_child(parent.id, index, child.store, child.id, Fast)
            .unwrap();
    }
    let initial =
        unsafe { (&mut *(&raw mut PEND)).fund(tree.allowance, extent(10, 2), memory::mapped) };
    let old = NonNull::new(ptr::with_exposed_provenance_mut(original.cr3)).unwrap();
    let root = tree.nodes[3];
    let mut active =
        unsafe { Usage::prepare_shared(root.store, root.id, control, old, 0, Fast) }.unwrap();
    unsafe { active.install() }.unwrap();
    let target = unsafe { Controls::current() }.cr3;
    TARGET.store(target, Release);
    let cage = boot
        .take_root_cage_seed()
        .unwrap()
        .publish(&HOME)
        .ok()
        .unwrap();
    let nest = unsafe {
        (&mut *(&raw mut NEST)).write(
            Nest::new(
                &mut *(&raw mut SPANS),
                &mut *(&raw mut MAPS),
                &mut *(&raw mut VIEWS),
                &mut *(&raw mut DECKS),
                &mut *(&raw mut LINKS),
            )
            .unwrap(),
        )
    };
    nest.track_members(unsafe { &mut *(&raw mut MEMBERS) })
        .unwrap();
    let destination = NestDestination::new(cage.directory(), &CLOSE);
    let publication = DeckPublication::new(RootSupply::new(initial.pend, &HOLDING), &DECK_CLOSE);
    let (mut owner, permit, _, _) = nest
        .publish(
            destination,
            active,
            unsafe { &mut *(&raw mut EFFECTS) },
            &SOURCE,
            publication,
            Fast,
        )
        .ok()
        .unwrap();
    owner
        .supply_shared_peers(unsafe { &mut *(&raw mut PAID) })
        .ok()
        .unwrap();
    let binding = owner.execution_binding();
    let stacks = unsafe { &mut *(&raw mut STACKS) };
    let client = unsafe { &mut *(&raw mut CLIENT) };
    CLIENT_BASE.store(client.range().start, Release);
    stacks.supply(0, client).ok().unwrap();
    let dispatchers = unsafe { &mut *(&raw mut DISPATCHERS) };
    dispatchers
        .supply(0, unsafe {
            &mut *ptr::with_exposed_provenance_mut::<Stack<BYTES>>(BASE)
        })
        .ok()
        .unwrap();
    let terminal = boot.terminal();
    let (units, room, set) = establish_in(
        boot.take_major().unwrap(),
        binding,
        stacks,
        unsafe { &mut *(&raw mut RECORDS) },
        unsafe { &mut *(&raw mut ADMISSIONS) },
        unsafe { &mut *(&raw mut PARTICIPANTS) },
        dispatchers,
    )
    .map_err(|f| f.reason)
    .unwrap();
    unsafe {
        (&mut *(&raw mut EXECUTION)).write(Execution {
            units,
            room,
            set,
            terminal,
        })
    };
    let founding = offer(&mut owner, unsafe { &mut *(&raw mut FOUNDING) });
    INPUT
        .acquire(|slot| {
            assert!(
                slot.replace(Input {
                    kernel: other[3],
                    binding,
                    permit,
                    founding
                })
                .is_none()
            )
        })
        .unwrap();
    wait(|| STEP.load(Acquire) == 1);
    assert!(founding.returned());
    let first = offer(&mut owner, unsafe { &mut *(&raw mut FIRST) });
    OFFER
        .acquire(|slot| assert!(slot.replace(first).is_none()))
        .unwrap();
    wait(|| STEP.load(Acquire) == 2);
    assert!(first.returned());
    let resumed = offer(&mut owner, unsafe { &mut *(&raw mut RESUME) });
    OFFER
        .acquire(|slot| assert!(slot.replace(resumed).is_none()))
        .unwrap();
    wait(|| STEP.load(Acquire) == 3);
    assert!(resumed.returned());
    assert_eq!(unsafe { Controls::current() }.cr3, target);
    core::hint::black_box((&owner, &tree));
    treaty::write(
        "PASS x86 cross-root Kernel Unit: actual K/T/K twice, Yield then original frame, Leave only after K restored\n",
    );
    guest::finish()
}

fn runtime() -> &'static Execution {
    unsafe { (&*(&raw const EXECUTION)).assume_init_ref() }
}

fn minor(cpu: usize, _: usize) -> ! {
    uefi_fixture::check_minor(&MINOR, cpu);
    // Leave the original input with the high dispatcher, which must be the
    // only consumer. Borrow its exact table identity here before switching.
    let mut root = None;
    wait(|| {
        root = INPUT
            .acquire(|input| input.as_ref().map(|i| i.kernel))
            .unwrap();
        root.is_some()
    });
    let root = root.unwrap();
    let original = unsafe { Controls::current() }.cr3;
    let (control, _) = unsafe { admit_root(cpu) }.unwrap();
    let control = unsafe { (&mut *(&raw mut MINOR_CONTROL)).write(control) };
    let k = root.store.material(root.id).unwrap().1.start();
    let expected = unsafe { control.prepare_root(k) }.unwrap();
    let old = NonNull::new(ptr::with_exposed_provenance_mut(original)).unwrap();
    let mut kernel =
        unsafe { Usage::prepare_shared(root.store, root.id, control, old, 0, Fast) }.unwrap();
    unsafe { kernel.install() }.unwrap();
    unsafe { (&mut *(&raw mut KERNEL)).write(kernel) };
    unsafe { runtime().set.run_in_context(expected, &ENTRY) }.unwrap()
}

fn kernel_unit(current: &mut Current) -> u64 {
    assert_eq!(unsafe { Controls::current() }.cr3, TARGET.load(Acquire));
    assert_eq!(
        unsafe { ptr::with_exposed_provenance::<u64>(MARK).read_volatile() },
        VALUE
    );
    let mut frame = MaybeUninit::<u64>::uninit();
    let address = frame.as_mut_ptr();
    let base = CLIENT_BASE.load(Acquire);
    let range = base..base + CLIENT_BYTES;
    let sample = || {
        let sp: usize;
        unsafe { asm!("mov {}, rsp", out(reg) sp, options(nostack, nomem, preserves_flags)) };
        assert!(range.contains(&sp));
    };
    assert!(range.contains(&address.addr()));
    sample();
    unsafe { address.write_volatile(FRAME_WORD) };
    let first = current.occupancy().unwrap();
    assert_eq!(RUNS.fetch_add(1, Release), 0);
    FRAME.store(address.addr(), Release);
    current.yield_now().unwrap();
    sample();
    let second = current.occupancy().unwrap();
    assert_eq!(first.unit(), second.unit());
    assert_eq!(first.admission(), second.admission());
    assert_ne!(first, second);
    assert_eq!(address.addr(), FRAME.load(Acquire));
    assert_eq!(unsafe { address.read_volatile() }, FRAME_WORD);
    assert_eq!(unsafe { Controls::current() }.cr3, TARGET.load(Acquire));
    assert_eq!(RUNS.fetch_add(1, Release), 1);
    VALUE
}

fn dispatch(_: &'static ()) -> ! {
    let kernel = unsafe { (&mut *(&raw mut KERNEL)).assume_init_mut() };
    let Execution {
        units,
        room,
        set,
        terminal,
    } = runtime();
    let input = take(&INPUT);
    let k = unsafe { Controls::current() }.cr3;
    let target = TARGET.load(Acquire);
    assert_ne!(k, target);
    let actual_sp: usize;
    unsafe { asm!("mov {}, rsp", out(reg) actual_sp, options(nostack,nomem,preserves_flags)) };
    assert!((BASE..MARK).contains(&actual_sp));
    let word = VALUE ^ FRAME_WORD;
    let saved = core::hint::black_box(&raw const word);
    assert!((BASE..MARK).contains(&saved.addr()));
    let unit = {
        let mut founding = unsafe { input.founding.bind_over(&mut *kernel) }.unwrap();
        unsafe { founding.install() }.unwrap();
        assert_eq!(unsafe { Controls::current() }.cr3, target);
        participation::attach_in(room, set, input.binding).unwrap();
        let unit = unsafe {
            create_with_context_permit(units, kernel_unit, input.binding, input.permit, None)
        }
        .unwrap();
        unsafe { founding.withdraw() }.unwrap();
        unit
    };
    assert_eq!(unsafe { Controls::current() }.cr3, k);
    admission::submit(units, room, unit).unwrap();
    STEP.store(1, Release);

    for turn in 1..=2 {
        let offered = take(&OFFER);
        let mut duty = unsafe { peer::prepare(units, room, set, &mut *kernel, offered) }
            .unwrap()
            .unwrap();
        let occupancy = duty.occupancy();
        assert_eq!(occupancy.unit(), unit);
        assert_eq!(unsafe { Controls::current() }.cr3, k);
        assert_eq!(duty.enter(*terminal), Err(occupancy::Error::Protection));
        duty.install().unwrap();
        assert_eq!(unsafe { Controls::current() }.cr3, target);
        duty.enter(*terminal).unwrap();
        assert_eq!(RUNS.load(Acquire), turn);
        assert_eq!(set.pending_leave(), Ok(None));
        assert_eq!(
            leave::vacate(units, room, set, occupancy),
            Err(occupancy::Error::Busy)
        );
        let mut duty = match duty.finish() {
            Err((occupancy::Error::Protection, original)) => original,
            _ => panic!("Leave escaped before K"),
        };
        duty.restore().unwrap();
        assert_eq!(unsafe { Controls::current() }.cr3, k);
        assert_eq!(unsafe { saved.read_volatile() }, word);
        assert_eq!(
            duty.finish().map_err(|(error, _)| error),
            Ok(Some(occupancy))
        );
        leave::vacate(units, room, set, occupancy).unwrap();
        if turn == 1 {
            STEP.store(2, Release);
        }
    }
    ending::finish_end(units, room, unit).unwrap();
    assert_eq!(units.reap(unit), Ok(End::Returned { value: VALUE }));
    STEP.store(3, Release);
    loop {
        core::hint::spin_loop();
    }
}
