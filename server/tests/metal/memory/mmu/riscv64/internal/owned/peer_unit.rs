//! One real Kernel Unit is occupied on K, entered on T, and settled on K.
use super::*;
use core::{
    ops::Range,
    ptr,
    sync::atomic::{
        AtomicU64,
        Ordering::{Acquire, Release},
    },
};
use guest::execution::Resident;
use {
    limen_server::{
        basis::{mapping::DeckPermit, pend::HoldingAccess, unit::End},
        cross::{
            admission,
            continuation::{Current, ending},
            custody::internal::{Binding, SharedPeers},
            founding::create_with_deck_permit,
            occupancy::{self, leave, peer, prepared},
            participation,
        },
        utils::sync::treaty::TurnLock,
    },
    metal::{
        description::treaty::devicetree::DeviceTree,
        memory::mmu::{internal::Peer, table::TableProgress, treaty::LocalContext},
        processor::treaty::{RiscvCpus, RuntimeEntry, Stack},
    },
};

struct Input {
    kernel: QualifiedRoot<CellPage>,
    firmware: Range<usize>,
    run: Run,
    deck_supply: &'static PendPool<DeckPermit>,
}

struct Run {
    kernel_satp: Context,
    target_satp: Context,
    binding: Binding,
    permit: HoldingAccess<DeckPermit>,
    founding: &'static Peer,
}

const HIGH_BYTES: usize = 64 * 1024;
const HIGH_BASE: usize = ALIAS as usize + 0x4_0000;

#[repr(C, align(4096))]
struct SharedStack(Stack<HIGH_BYTES>);
static mut HIGH_BACKING: SharedStack = SharedStack(Stack::new());
static mut HIGH_CONTROL: MaybeUninit<LocalContext<'static>> = MaybeUninit::uninit();
static mut HIGH_RUNTIME: MaybeUninit<High> = MaybeUninit::uninit();
static HIGH_ENTRY: RuntimeEntry<()> = RuntimeEntry::new(run_high, ());
static FUNDED_FOUNDED: AtomicU64 = AtomicU64::new(0);
static FUNDED_RUNS: AtomicU64 = AtomicU64::new(0);
static FUNDED_COMPARE: AtomicU64 = AtomicU64::new(0);
static STOP_PHASE: AtomicU64 = AtomicU64::new(0);
static STOP_STARTED: AtomicU64 = AtomicU64::new(0);
static STOP_COMPARE: AtomicU64 = AtomicU64::new(0);
static STOP_RETURNED: AtomicU64 = AtomicU64::new(0);
static STOP_RELEASE: AtomicU64 = AtomicU64::new(0);
static ORDINARY_DONE: AtomicU64 = AtomicU64::new(0);
static HIGH_DONE: AtomicU64 = AtomicU64::new(0);
static TARGET_ISSUED: AtomicU64 = AtomicU64::new(0);
static CLOSED_WHILE_ISSUED: AtomicU64 = AtomicU64::new(0);

struct High {
    kernel: Usage<'static, 'static, CellPage>,
    firmware: Range<usize>,
    run: Run,
    deck_supply: &'static PendPool<DeckPermit>,
}

/// Both roots install the same exclusively owned stack bytes, not two copies
/// at the same VA. The rest of the mutable image keeps its original mapping.
pub(super) fn map_high_stack(tree: &mut Tree<'_>, image: PhysicalRange) {
    let physical = (&raw mut HIGH_BACKING).addr() as u64;
    assert!(physical.is_multiple_of(PAGE));
    let bytes = HIGH_BYTES as u64;
    assert!(image.covers(extent(physical, physical + bytes)));
    let start = image.start().get();
    let end = image.end().get();
    if start < physical {
        tree.identity(extent(start, physical), LeafAccess::ReadWrite);
    }
    if physical + bytes < end {
        tree.identity(extent(physical + bytes, end), LeafAccess::ReadWrite);
    }
    for offset in (0..bytes).step_by(PAGE as usize) {
        tree.map(
            HIGH_BASE as u64 + offset,
            PhysicalAddress::new(physical + offset),
            LeafAccess::ReadWrite,
        );
    }
    let guard = HIGH_BASE as u64 - PAGE;
    let leaf = tree.find(0, guard).expect("original guard neighbor table");
    let index = FORMAT.index(InternalAddress::new(guard), 0).unwrap();
    assert_eq!(read_private(leaf.store, leaf.id, index, Fast).unwrap(), 0);
}

fn inspect_dispatcher(execution: &Resident) {
    if crate::HIGH_PEER_STACK {
        let stack = execution.dispatchers.resident_stack_range().unwrap();
        assert_eq!(stack, HIGH_BASE..HIGH_BASE + HIGH_BYTES);
        let sp: usize;
        unsafe { asm!("mv {}, sp", out(reg) sp, options(nostack, nomem)) };
        assert!(stack.contains(&sp));
    }
}

fn high_permissions() {
    assert_eq!(unsafe { load_guard(HIGH_BASE - PAGE as usize) }, 1);
    assert_eq!(unsafe { load_guard((&raw mut HIGH_BACKING).addr()) }, 1);
    // If fetch were erroneously allowed, this is the known two-instruction
    // witness initialized while the exclusive stack was still unused.
    assert_eq!(
        unsafe { (HIGH_BASE as *const u64).read_volatile() },
        0x0000_8067_0250_0513
    );
    unsafe { super::mapping_tests::image::expect_fetch_fault(HIGH_BASE as u64) };
}

#[unsafe(naked)]
unsafe extern "C" fn load_guard(address: usize) -> usize {
    core::arch::naked_asm!(
        ".option push",
        ".option norvc",
        "csrrci a1, sstatus, 2",
        "csrr a2, stvec",
        "csrr a3, sepc",
        "csrr a4, scause",
        "csrr a5, stval",
        "lla t0, 2f",
        "csrw stvec, t0",
        "1:",
        "ld zero, 0(a0)",
        "li a0, 0",
        "j 3f",
        ".balign 4",
        "2:",
        "csrr t0, scause",
        "li t1, 13",
        "bne t0, t1, 4f",
        "csrr t0, stval",
        "bne t0, a0, 4f",
        "csrr t0, sepc",
        "lla t1, 1b",
        "bne t0, t1, 4f",
        "li a0, 1",
        "j 5f",
        "4:",
        "li a0, 0",
        "5:",
        "lla t0, 3f",
        "csrw sepc, t0",
        "sret",
        "3:",
        "csrw stvec, a2",
        "csrw sepc, a3",
        "csrw scause, a4",
        "csrw stval, a5",
        "csrw sstatus, a1",
        "ret",
        ".option pop",
    )
}

static INPUT: TurnLock<Option<Input>> = TurnLock::new(None);
static OFFER: TurnLock<Option<&'static Peer>> = TurnLock::new(None);
static RETURNED: TurnLock<Option<QualifiedRoot<CellPage>>> = TurnLock::new(None);
static FOUNDED: AtomicU64 = AtomicU64::new(0);
static WITHDRAWN: AtomicU64 = AtomicU64::new(0);
static TARGET: AtomicU64 = AtomicU64::new(0);
static RAN: AtomicU64 = AtomicU64::new(0);
static YIELDED: AtomicU64 = AtomicU64::new(0);
static FRAME: AtomicU64 = AtomicU64::new(0);
const FRAME_WORD: u64 = 0x935f_74d2_10b3_9626;
static mut PAID_PEERS: SharedPeers<1> =
    [const { metal::memory::mmu::internal::PeerSlots::new() }; 2];
static mut FIRST: MaybeUninit<Peer> = MaybeUninit::uninit();
static mut CLOSED: MaybeUninit<Peer> = MaybeUninit::uninit();
static mut NEXT: MaybeUninit<Peer> = MaybeUninit::uninit();
static mut PAID: MaybeUninit<Peer> = MaybeUninit::uninit();
static mut FUNDED: MaybeUninit<Peer> = MaybeUninit::uninit();
static mut RESUME: MaybeUninit<Peer> = MaybeUninit::uninit();
static mut STOP_FOUNDING: MaybeUninit<Peer> = MaybeUninit::uninit();
static mut STOP_ENTER: MaybeUninit<Peer> = MaybeUninit::uninit();
static mut STOP_RESUME: MaybeUninit<Peer> = MaybeUninit::uninit();
static mut USER_FOUNDING: MaybeUninit<Peer> = MaybeUninit::uninit();
static mut USER_ENTER: MaybeUninit<Peer> = MaybeUninit::uninit();
static mut USER_RESUME: MaybeUninit<Peer> = MaybeUninit::uninit();
static mut ORDINARY_USER_FIRST: MaybeUninit<Peer> = MaybeUninit::uninit();
static mut ORDINARY_USER_ENTER: MaybeUninit<Peer> = MaybeUninit::uninit();
static mut ORDINARY_USER_RESUME: MaybeUninit<Peer> = MaybeUninit::uninit();
static ORDINARY_USER_PHASE: AtomicU64 = AtomicU64::new(0);

fn offer(owner: &mut Custody<'_, '_>, slot: &'static mut MaybeUninit<Peer>) -> &'static Peer {
    let mut scratch = [const { None }; 2];
    let prepared = owner
        .prepare_shared_offer::<SHARE_VIEWS, SHARE_MEMBERS>(&mut scratch)
        .unwrap();
    unsafe {
        owner.share_installed_deck::<SHARE_VIEWS, SHARE_MEMBERS, SHARE_TURNS>(
            prepared,
            smp::peer(),
            slot,
        )
    }
    .unwrap()
}

#[inline(never)]
pub(super) fn check(
    owner: &mut Custody<'_, '_>,
    tree: &Tree<'_>,
    boot: &mut Boot<'_>,
    range: PhysicalRange,
    permit: HoldingAccess<DeckPermit>,
    deck_supply: &'static PendPool<DeckPermit>,
) {
    let original = tree.allowance.balance().unwrap();
    let mut kernel = Tree {
        first_slot: CAPACITY,
        allowance: tree.allowance,
        handle: tree.handle,
        nodes: [None; CAPACITY],
        count: 0,
    };
    let node = prepare_working_tree(&mut kernel, boot, range, None, &REPLACEMENT);
    let physical = node.store.material(node.id).unwrap().1.start();
    let root = unsafe { QualifiedRoot::prepare(node.store, node.id, Fast) }.unwrap();
    let target_satp = Context::current().unwrap();
    let kernel_satp = Context::paged(FORMAT, physical).unwrap();
    assert_ne!(target_satp, kernel_satp);
    TARGET.store(target_satp.bits(), Release);
    owner
        .supply_shared_peers(unsafe { &mut *(&raw mut PAID_PEERS) })
        .ok()
        .unwrap();
    let binding = owner.execution_binding();
    if crate::HIGH_PEER_STACK {
        // T is already confirmed on this owner and both frozen roots have
        // the exact high RW mapping. No high Rust reference existed earlier.
        let stack = ptr::with_exposed_provenance_mut::<Stack<HIGH_BYTES>>(HIGH_BASE);
        unsafe { stack.cast::<u64>().write_volatile(0x0000_8067_0250_0513) };
        smp::start_high(boot, binding, unsafe { &mut *stack });
    }
    let founding = offer(owner, unsafe { &mut *(&raw mut FIRST) });
    let input = Input {
        kernel: root,
        firmware: boot.device_tree().unwrap(),
        deck_supply,
        run: Run {
            kernel_satp,
            target_satp,
            binding,
            permit,
            founding,
        },
    };
    INPUT
        .acquire(|slot| assert!(slot.replace(input).is_none()))
        .unwrap();
    if !crate::HIGH_PEER_STACK {
        smp::start_peer_unit_switch();
    }
    smp::await_condition(
        || FOUNDED.load(Acquire) == 1,
        "original Unit published on target",
    );
    assert!(founding.returned());
    assert_eq!(RAN.load(Acquire), 0);
    let closed = offer(owner, unsafe { &mut *(&raw mut CLOSED) });
    OFFER
        .acquire(|slot| assert!(slot.replace(closed).is_none()))
        .unwrap();
    if crate::HIGH_PEER_STACK {
        smp::await_condition(
            || TARGET_ISSUED.load(Acquire) == 1,
            "original target write while readback is still pending",
        );
        assert!(!closed.returned());
        assert_eq!(RAN.load(Acquire), 0);
        assert_eq!(Context::current(), Some(target_satp));
        assert_eq!(
            tree.allowance.balance().unwrap().occupied().get(),
            original.occupied().get() + kernel.count as u64 * PAGE
        );
        assert!(RETURNED.acquire(|slot| slot.is_none()).unwrap());
        for table in tree.nodes.iter().chain(&kernel.nodes).flatten() {
            assert_eq!(table.store.locate(table.allocation), Ok(Some(table.id)));
        }
        closed.close();
        assert!(!closed.returned());
        CLOSED_WHILE_ISSUED.store(1, Release);
    }
    smp::await_condition(
        || WITHDRAWN.load(Acquire) == 1,
        "rejected branch withdrew its native use",
    );
    assert!(closed.returned());
    assert_eq!(RAN.load(Acquire), 0);
    if crate::HIGH_PEER_STACK {
        metal::boot::treaty::write(
            "PASS issued root retention: native write pending, both roots and shared stack retained, closed without entering, K restored before returning peer\n",
        );
    }
    let dispatch = offer(owner, unsafe { &mut *(&raw mut NEXT) });
    OFFER
        .acquire(|slot| assert!(slot.replace(dispatch).is_none()))
        .unwrap();
    smp::await_condition(|| YIELDED.load(Acquire) == 1, "old Yield settled on K");
    assert_eq!(RAN.load(Acquire), 1);
    assert!(dispatch.returned());
    let resumed = offer(owner, unsafe { &mut *(&raw mut RESUME) });
    OFFER
        .acquire(|slot| assert!(slot.replace(resumed).is_none()))
        .unwrap();
    if crate::HIGH_PEER_STACK {
        smp::await_condition(
            || ORDINARY_DONE.load(Acquire) == 1,
            "ordinary Unit ended at K",
        );
        assert!(resumed.returned());
        for (slot, phase) in [
            (&raw mut ORDINARY_USER_FIRST, 1),
            (&raw mut ORDINARY_USER_ENTER, 2),
            (&raw mut ORDINARY_USER_RESUME, 3),
        ] {
            let fresh = offer(owner, unsafe { &mut *slot });
            OFFER
                .acquire(|position| assert!(position.replace(fresh).is_none()))
                .unwrap();
            smp::await_condition(
                || ORDINARY_USER_PHASE.load(Acquire) >= phase,
                "ordinary User returned its exact T Peer",
            );
            assert!(fresh.returned());
        }
        let funded = offer(owner, unsafe { &mut *(&raw mut FUNDED) });
        OFFER
            .acquire(|slot| assert!(slot.replace(funded).is_none()))
            .unwrap();
        smp::await_condition(
            || FUNDED_FOUNDED.load(Acquire) == 1,
            "original finite T Unit published and K restored",
        );
        assert!(funded.returned());
        let paid = offer(owner, unsafe { &mut *(&raw mut PAID) });
        OFFER
            .acquire(|slot| assert!(slot.replace(paid).is_none()))
            .unwrap();
        smp::await_condition(
            || STOP_PHASE.load(Acquire) == 1,
            "finite T execution completed before the stop witness",
        );
        assert!(paid.returned());
        for (position, stage) in [
            (&raw mut STOP_FOUNDING, 2),
            (&raw mut STOP_ENTER, 3),
            (&raw mut STOP_RESUME, 4),
            (&raw mut USER_FOUNDING, 5),
            (&raw mut USER_ENTER, 6),
            (&raw mut USER_RESUME, 7),
        ] {
            let fresh = offer(owner, unsafe { &mut *position });
            OFFER
                .acquire(|slot| assert!(slot.replace(fresh).is_none()))
                .unwrap();
            smp::await_condition(
                || STOP_PHASE.load(Acquire) >= stage,
                "funded stop witness returned to the original K root",
            );
            assert!(fresh.returned());
        }
        smp::await_condition(
            || HIGH_DONE.load(Acquire) == 1,
            "high Dispatcher finished at K",
        );
        assert!(paid.returned());
    } else {
        smp::wait_peer_unit_switch();
    }
    assert_eq!(RAN.load(Acquire), 2);
    assert!(resumed.returned());
    assert_eq!(Context::current(), Some(target_satp));
    if crate::HIGH_PEER_STACK {
        assert_eq!(
            tree.allowance.balance().unwrap().occupied().get(),
            original.occupied().get() + kernel.count as u64 * PAGE
        );
        assert!(RETURNED.acquire(|slot| slot.is_none()).unwrap());
        metal::boot::treaty::write(
            "PASS high Dispatcher: two owned roots, exact shared stack, native Guard and NX, yielded frame, K restored, both roots retained\n",
        );
        metal::boot::treaty::write(
            "PASS published predecessor: wrong home and same Deck refused; exact fresh T Peer used; closed Peer restored before release\n",
        );
        guest::finish()
    }
    let kernel_root = RETURNED.acquire(|slot| slot.take().unwrap()).unwrap();
    assert_eq!(kernel_root.id(), node.id);
    let mut retirement = kernel_root.begin_retirement(Fast).ok().unwrap();
    assert!(
        (0..(CAPACITY * 8 + 4))
            .any(|_| retirement.advance(Fast).unwrap() == TableProgress::Complete)
    );
    assert_eq!(tree.allowance.balance(), Ok(original));
    for node in kernel.nodes.iter().flatten() {
        assert_eq!(node.store.locate(node.allocation), Ok(None));
    }
    metal::boot::treaty::write(
        "PASS actual peer Unit: occupied on K, closed-T rollback without Leave, fresh occupancy entered on T, Yield and exact frame resumed, K restored before each Leave settlement\n",
    );
}

fn wait_offer() -> &'static Peer {
    let mut offered = None;
    smp::await_condition(
        || {
            offered = OFFER.acquire(|slot| slot.take()).unwrap();
            offered.is_some()
        },
        "original owner supplied dispatch peer",
    );
    offered.unwrap()
}

fn observe(root: Context, word: u64) {
    assert_eq!(Context::current(), Some(root));
    assert_eq!(unsafe { (ALIAS as *const u64).read_volatile() }, word);
}

#[inline(never)]
fn unit_body(current: &mut Current) -> u64 {
    let physical_stack: usize;
    unsafe { asm!("mv {}, sp", out(reg) physical_stack, options(nostack, nomem)) };
    assert!(smp::client_stack().contains(&physical_stack));
    assert_eq!(current.occupancy().unwrap().processor(), smp::peer());
    let satp = Context::from_bits(TARGET.load(Acquire)).unwrap();
    observe(satp, WITNESS.0[0]);
    assert_eq!(RAN.fetch_add(1, Release), 0);
    let original = current.occupancy().unwrap();
    let frame_word = FRAME_WORD;
    let frame = &raw const frame_word;
    assert!(smp::client_stack().contains(&frame.addr()));
    FRAME.store(frame.addr() as u64, Release);

    current.yield_now().unwrap();

    let resumed = current.occupancy().unwrap();
    assert_eq!(resumed.unit(), original.unit());
    assert_eq!(resumed.admission(), original.admission());
    assert_eq!(resumed.processor(), original.processor());
    assert_ne!(resumed, original);
    assert_eq!(FRAME.load(Acquire), frame.addr() as u64);
    assert_eq!(unsafe { frame.read_volatile() }, FRAME_WORD);
    observe(satp, WITNESS.0[0]);
    assert_eq!(RAN.fetch_add(1, Release), 1);
    WITNESS.0[0]
}

#[inline(never)]
fn describe(firmware: &Range<usize>) -> RiscvMmu<'static> {
    // The original Boot retains these immutable pages in both actual roots.
    let bytes = unsafe { core::slice::from_raw_parts(firmware.start as *const u8, firmware.len()) };
    let tree = DeviceTree::new(bytes).unwrap();
    let cpus = RiscvCpus::read(&tree).unwrap().unwrap();
    RiscvMmu::describe(&cpus.cpu(smp::peer() as u64).unwrap())
        .unwrap()
        .unwrap()
}

pub(super) fn start_high(processor: usize, _: usize) -> ! {
    assert_eq!(processor, smp::peer());
    let mut input = None;
    smp::await_condition(
        || {
            input = INPUT.acquire(|slot| slot.take()).unwrap();
            input.is_some()
        },
        "original bound roots supplied",
    );
    let Input {
        kernel,
        firmware,
        run,
        deck_supply,
    } = input.unwrap();
    let native = describe(&firmware);
    // This original CPU is the only accessor. The control is not on the
    // abandoned bootstrap stack and is moved with the held kernel root.
    let control = unsafe { (&mut *(&raw mut HIGH_CONTROL)).write(admit_context(native).unwrap()) };
    let expected = unsafe { control.prepare_context(run.kernel_satp) }.unwrap();
    let mut kernel = unsafe { kernel.bind(control, Fast) }
        .map_err(|(_, e)| e)
        .unwrap();
    unsafe { kernel.install() }.unwrap();
    assert_eq!(Context::current(), Some(run.kernel_satp));
    unsafe {
        (&raw mut HIGH_RUNTIME).write(MaybeUninit::new(High {
            kernel,
            firmware,
            run,
            deck_supply,
        }))
    };
    unsafe {
        smp::execution()
            .dispatchers
            .run_in_context(expected, &HIGH_ENTRY)
    }
    .unwrap()
}

fn publish_home(
    kernel: Usage<'static, 'static, CellPage>,
    supply: &'static PendPool<DeckPermit>,
) -> Custody<'static, 'static> {
    use limen_server::{
        basis::{
            cage::ObjectRoots,
            mapping::{LinkStorage, NestClose, NestDestination},
        },
        cross::custody::internal::{Effects, Source},
    };
    static HOME: CageStorage = CageStorage::new();
    static QUALIFICATION: mapping::Qualification = mapping::Qualification::new();
    static SOURCE: Source = Source::new(&QUALIFICATION);
    static HOLDING: HoldingSlot<DeckPermit> = HoldingSlot::new();
    static CLOSE: DeckClose = DeckClose::new();
    static mut ROOTS: ObjectRoots<1> = ObjectRoots::new();
    static OWNER: NestClose = NestClose::with_roots(unsafe { &mut *(&raw mut ROOTS) });
    static mut NEST: MaybeUninit<NestStorage> = MaybeUninit::uninit();
    static mut SPANS: SpanStorage<0> = SpanStorage::new();
    static mut MEMOS: MemoStorage<0> = MemoStorage::new();
    static mut VIEWS: ViewStorage<0> = ViewStorage::new();
    static mut DECKS: DeckStorage<1> = DeckStorage::new();
    static mut LINKS: LinkStorage<1> = LinkStorage::new();
    static mut EFFECTS: Effects<0> = Effects::new();
    let nest = unsafe {
        (&mut *(&raw mut NEST)).write(
            NestStorage::new(
                &mut *(&raw mut SPANS),
                &mut *(&raw mut MEMOS),
                &mut *(&raw mut VIEWS),
                &mut *(&raw mut DECKS),
                &mut *(&raw mut LINKS),
            )
            .unwrap(),
        )
    };
    let home = HOME.create().unwrap();
    let (custody, _, _, _) = nest
        .publish(
            NestDestination::new(home.directory(), &OWNER),
            kernel,
            unsafe { &mut *(&raw mut EFFECTS) },
            &SOURCE,
            DeckPublication::new(RootSupply::new(supply, &HOLDING), &CLOSE),
            Fast,
        )
        .map_err(|(_, _, error)| error)
        .unwrap();
    custody
}

fn run_high(_: &'static ()) -> ! {
    let High {
        kernel,
        firmware,
        run,
        deck_supply,
    } = unsafe { (&raw mut HIGH_RUNTIME).read().assume_init() };
    let execution = smp::execution();
    inspect_dispatcher(execution);
    high_permissions();
    let mut kernel = publish_home(kernel, deck_supply);
    let (target, permit) = (run.binding, run.permit);
    drive(execution, &mut Predecessor::Owned(&mut kernel), run);
    ORDINARY_DONE.store(1, Release);
    unsafe { super::shared_stop::TRAP.install() }.unwrap();
    check_ordinary_user(execution, &mut kernel, target, permit);
    check_funded_peer(execution, &firmware, &mut kernel, target, permit);
    HIGH_DONE.store(1, Release);
    // The original high stack and both roots remain live through the
    // terminal witness. This case never switches the active stack to Bare.
    loop {
        core::hint::black_box(&kernel);
        core::hint::spin_loop();
    }
}

#[inline(never)]
fn check_ordinary_user(
    execution: &'static Resident,
    kernel: &mut Custody<'_, '_>,
    target: Binding,
    permit: HoldingAccess<DeckPermit>,
) {
    use limen_server::{basis::cage::CloseProgress, cross::founding::create_user_local};

    static USER_CAGE: CageStorage = CageStorage::new();
    let (units, room, set) = (&execution.units, &execution.room, &execution.dispatchers);
    let cage = USER_CAGE.create().unwrap();
    let original = Context::current().unwrap();
    let home = kernel.execution_binding();
    let founding = wait_offer();
    let mut target_use = unsafe { kernel.bind_successor(home, target, founding) }.unwrap();
    unsafe { target_use.install() }.unwrap();
    assert_ne!(Context::current(), Some(original));
    let unit = unsafe {
        create_user_local(
            units,
            limen_server::entry::hook::user(super::user::unit_image()),
            target,
            permit,
            cage.reference(),
        )
    }
    .unwrap();
    unsafe { target_use.withdraw() }.unwrap();
    drop(target_use);
    observe(original, REPLACEMENT.0[0]);
    admission::submit(units, room, unit).unwrap();
    ORDINARY_USER_PHASE.store(1, Release);

    let mut enter = || {
        let fresh = wait_offer();
        let mut dispatch = unsafe { peer::prepare_owned(units, room, set, kernel, home, fresh) }
            .unwrap()
            .unwrap();
        let occupancy = dispatch.occupancy();
        assert_eq!(occupancy.unit(), unit);
        dispatch.install().unwrap();
        assert_ne!(Context::current(), Some(original));
        dispatch.enter(execution.terminal).unwrap();
        assert_eq!(set.pending_leave(), Ok(None));
        assert_eq!(
            leave::vacate(units, room, set, occupancy),
            Err(occupancy::Error::Busy)
        );
        dispatch.restore().unwrap();
        observe(original, REPLACEMENT.0[0]);
        assert!(fresh.returned());
        assert_eq!(
            dispatch.finish().map_err(|(error, _)| error),
            Ok(Some(occupancy))
        );
        leave::vacate(units, room, set, occupancy).unwrap();
        occupancy
    };
    let yielded = enter();
    ORDINARY_USER_PHASE.store(2, Release);
    let exited = enter();
    assert_ne!(yielded, exited);
    assert_eq!(yielded.admission(), exited.admission());
    ending::finish_end(units, room, unit).unwrap();
    assert_eq!(units.reap(unit), Ok(End::Returned { value: 0x6d5 }));
    cage.begin_close().unwrap();
    assert!((0..16).any(|_| cage.advance_close(Fast).unwrap() == CloseProgress::Retired));
    ORDINARY_USER_PHASE.store(3, Release);
    metal::boot::treaty::write(
        "PASS ordinary T User: native Yield and Exit, two fresh Peers, K restored before each Leave
",
    );
}

#[inline(never)]
fn check_funded_peer(
    execution: &'static Resident,
    firmware: &Range<usize>,
    kernel: &mut Custody<'_, '_>,
    target: Binding,
    permit: HoldingAccess<DeckPermit>,
) {
    use super::shared_stop;
    use core::time::Duration;
    use {
        limen_server::{
            basis::{
                room::{Occupancy, PeriodSettlement},
                sign::Sign,
                unit::Lifecycle,
            },
            cross::{
                founding::{self, create_funded_peer},
                occupancy::charge::{
                    self,
                    entry::{enter_funded, enter_funded_peer},
                    settlement::vacate_funded,
                },
                participation::funded,
            },
        },
        metal::{
            chrono::treaty::{LocalTiming, StopBounds, TimingBounds},
            interrupt::{
                treaty::StopSource,
                treaty::reception::supervisor::{Reception, Supervisor},
            },
            processor::description::riscv64::isa::RiscvIsa,
        },
        metal_riscv64::{chrono::counter::Counter, interrupt::timer::Timer},
    };
    use {
        metal::interrupt::treaty::AbsoluteTimer, metal_riscv64::chrono::description::RiscvTimebase,
    };
    let (units, room, set) = (&execution.units, &execution.room, &execution.dispatchers);
    let ordinary = room.local_participation(set).unwrap();
    assert_eq!(room.begin_detach(ordinary), Ok(None));
    room.detach(set, ordinary).unwrap();
    shared_stop::funded_receiver(execution);

    let bytes = unsafe { core::slice::from_raw_parts(firmware.start as *const u8, firmware.len()) };
    let description = DeviceTree::new(bytes).unwrap();
    let cpus = RiscvCpus::read(&description).unwrap().unwrap();
    let hart = smp::peer() as u64;
    let cpu = cpus.cpu(hart).unwrap();
    let isa = RiscvIsa::describe(&cpu).unwrap().unwrap();
    let timebase = RiscvTimebase::describe(&description).unwrap().unwrap();
    let lines = Supervisor::take().unwrap();
    static mut COUNTER: MaybeUninit<Counter<'static>> = MaybeUninit::uninit();
    static mut LINE: MaybeUninit<Reception> = MaybeUninit::uninit();
    static mut SOURCE: MaybeUninit<StopSource<Timer<'static>>> = MaybeUninit::uninit();
    static mut SIGN: MaybeUninit<Sign<'static, 1, Occupancy>> = MaybeUninit::uninit();
    static mut PERIODS: [Option<PeriodSettlement>; 1] = [None];
    let counter = unsafe {
        (&mut *(&raw mut COUNTER))
            .write(Counter::admit::<guest::CounterRegister>(timebase, hart).unwrap())
    };
    let line = unsafe { (&mut *(&raw mut LINE)).write(lines.timer) };
    let mut timer =
        unsafe { Timer::admit_sstc::<guest::SstcRegisters>(&cpu, isa, counter, line) }.unwrap();
    unsafe { timer.clear() }.unwrap();
    let timer = unsafe { (&mut *(&raw mut SOURCE)).write(StopSource::new(timer)) };
    let clock = counter.clock();
    let sign = unsafe { (&mut *(&raw mut SIGN)).write(Sign::new(clock)) };
    let start = clock.sample().unwrap();
    let hertz = clock.frequency();
    let timing = unsafe {
        LocalTiming::admit(
            clock,
            TimingBounds {
                minimum_hertz: hertz,
                maximum_hertz: hertz,
                count_error: 1,
                valid: 0..=start.count() + 4 * hertz.get(),
            },
        )
    }
    .unwrap();
    let config = funded::FundConfig {
        opens: clock.deadline(start.count()),
        shuts: start.after(Duration::from_secs(2)).unwrap(),
        quota: Duration::from_millis(800),
        ceiling: Duration::from_millis(260),
        stop: StopBounds {
            elapsed: Duration::from_millis(120),
            charged: Duration::from_millis(120),
            start: Duration::from_millis(20),
        },
    };
    let prepared =
        unsafe { funded::PreparedFund::new(timer, timing, config, sign, &mut *(&raw mut PERIODS)) }
            .unwrap();
    let home = kernel.execution_binding();
    let fund = unsafe { funded::attach_fund_in_deck(room, set, prepared, home) }.unwrap();
    let original_root = Context::current().unwrap();
    let offered = wait_offer();
    let mut installation = unsafe { kernel.bind_successor(home, target, offered) }.unwrap();
    let tail = Duration::from_millis(5);
    assert_eq!(
        unsafe {
            create_funded_peer(
                units,
                room,
                fund,
                paid_work,
                tail,
                home,
                target,
                permit,
                &installation,
            )
        },
        Err(founding::Error::Protection)
    );
    unsafe { installation.install() }.unwrap();
    let target_root = Context::from_bits(TARGET.load(Acquire)).unwrap();
    observe(target_root, WITNESS.0[0]);
    assert!(
        unsafe {
            create_funded_peer(
                units,
                room,
                fund,
                paid_work,
                tail,
                target,
                target,
                permit,
                &installation,
            )
        }
        .is_err()
    );
    let unit = unsafe {
        create_funded_peer(
            units,
            room,
            fund,
            paid_work,
            tail,
            home,
            target,
            permit,
            &installation,
        )
    }
    .unwrap();
    assert_eq!(units.lifecycle(unit), Ok(Lifecycle::Living));
    assert_eq!(set.pending_leave(), Ok(None));
    unsafe { installation.withdraw() }.unwrap();
    drop(installation);
    observe(original_root, REPLACEMENT.0[0]);
    admission::submit(units, room, unit).unwrap();
    assert_eq!(
        enter_funded(units, room, set, execution.terminal, fund, sign),
        Err(charge::FundError::Execution(charge::Reason::Unsupported))
    );
    let period = room.funded_period(set, fund).unwrap();
    assert!(
        unsafe {
            enter_funded_peer(
                units,
                room,
                set,
                execution.terminal,
                fund,
                sign,
                kernel,
                target,
                offered,
            )
        }
        .is_err()
    );
    assert_eq!(set.pending_leave(), Ok(None));
    assert_eq!(FUNDED_RUNS.load(Acquire), 0);
    FUNDED_FOUNDED.store(1, Release);
    let fresh = wait_offer();
    let occupancy = unsafe {
        enter_funded_peer(
            units,
            room,
            set,
            execution.terminal,
            fund,
            sign,
            kernel,
            target,
            fresh,
        )
    }
    .unwrap()
    .unwrap();
    observe(original_root, REPLACEMENT.0[0]);
    assert_eq!(occupancy.unit(), unit);
    assert_eq!(FUNDED_RUNS.load(Acquire), 1);
    assert_eq!(FUNDED_COMPARE.load(Acquire), comparison());
    assert_eq!(set.pending_leave(), Ok(Some(occupancy)));
    let result = vacate_funded(units, room, set, fund, occupancy).unwrap();
    assert_eq!((result.period, result.occupancy), (period, occupancy));
    assert!(result.evidence.minimum >= Duration::from_micros(50));
    assert_eq!(result.spent, result.evidence.maximum);
    assert_eq!(result.free + result.spent, Duration::from_millis(800));
    assert_eq!(set.pending_leave(), Ok(None));
    assert_eq!(
        vacate_funded(units, room, set, fund, occupancy),
        Err(charge::FundError::Execution(charge::Reason::Gone))
    );
    ending::finish_end(units, room, unit).unwrap();
    assert_eq!(
        units.reap(unit),
        Ok(End::Returned {
            value: WITNESS.0[0]
        })
    );
    drain_fund_comparison(execution, fund, sign, clock);
    STOP_PHASE.store(1, Release);
    check_funded_stop(execution, kernel, target, permit, fund, sign);
    drain_fund_comparison(execution, fund, sign, clock);
    check_funded_user(execution, kernel, target, permit, fund, sign);
    funded::begin_fund_detach(room, fund).unwrap();
    drain_fund_comparison(execution, fund, sign, clock);
    funded::detach_fund(room, set, fund, sign).unwrap();
    metal::boot::treaty::write(
        "PASS funded T execution: original comparison, real T Unit, K restored, original Charge paid once\n",
    );
}

fn drain_fund_comparison(
    execution: &'static Resident,
    fund: limen_server::basis::room::FundId,
    sign: &limen_server::basis::sign::Sign<'_, 1, limen_server::basis::room::Occupancy>,
    clock: &metal::chrono::treaty::Clock,
) {
    use limen_server::cross::park::DeadlineProgress;
    let until = clock.sample().unwrap().count() + clock.frequency().get() / 2;
    loop {
        match super::rooted_fund::service(execution, fund, sign, clock, until) {
            DeadlineProgress::Idle => break,
            DeadlineProgress::AwaitInterrupt => super::rooted_fund::receive_idle(until),
            other => panic!("original Fund comparison not settled: {other:?}"),
        }
    }
}

#[inline(never)]
fn check_funded_stop(
    execution: &'static Resident,
    kernel: &mut Custody<'_, '_>,
    target: Binding,
    permit: HoldingAccess<DeckPermit>,
    fund: limen_server::basis::room::FundId,
    sign: &limen_server::basis::sign::Sign<'_, 1, limen_server::basis::room::Occupancy>,
) {
    use core::time::Duration;
    use limen_server::{
        basis::unit::Lifecycle,
        cross::{
            founding::create_preemptible_funded_peer,
            occupancy::charge::{self, entry::enter_funded_peer, settlement::vacate_funded},
        },
    };

    let (units, room, set) = (&execution.units, &execution.room, &execution.dispatchers);
    let home = kernel.execution_binding();
    let original = Context::current().unwrap();
    let target_root = Context::from_bits(TARGET.load(Acquire)).unwrap();
    let founding = wait_offer();
    let mut installed = unsafe { kernel.bind_successor(home, target, founding) }.unwrap();
    unsafe { installed.install() }.unwrap();
    let span = (&raw const limen_peer_stop_span_start).addr()
        ..(&raw const limen_peer_stop_span_end).addr();
    let unit = unsafe {
        create_preemptible_funded_peer(
            units,
            room,
            fund,
            work_until_stopped,
            Duration::from_millis(10),
            span,
            home,
            target,
            permit,
            &installed,
        )
    }
    .unwrap();
    unsafe { installed.withdraw() }.unwrap();
    drop(installed);
    observe(original, REPLACEMENT.0[0]);
    admission::submit(units, room, unit).unwrap();
    STOP_PHASE.store(2, Release);

    let period = room.funded_period(set, fund).unwrap();
    let before = super::shared_stop::FUND_INTERRUPTS.load(Acquire);
    let first = wait_offer();
    let interrupted = unsafe {
        enter_funded_peer(
            units,
            room,
            set,
            execution.terminal,
            fund,
            sign,
            kernel,
            target,
            first,
        )
    }
    .unwrap()
    .unwrap();
    observe(original, REPLACEMENT.0[0]);
    assert!(first.returned());
    assert_eq!(interrupted.unit(), unit);
    assert_eq!(STOP_STARTED.load(Acquire), 1);
    assert_eq!(STOP_RETURNED.load(Acquire), 0);
    assert_eq!(
        super::shared_stop::FUND_INTERRUPTS.load(Acquire),
        before + 1
    );
    assert_eq!(
        super::shared_stop::FUND_INTERRUPT_ROOT.load(Acquire) as u64,
        target_root.bits()
    );
    assert_eq!(
        super::shared_stop::FUND_INTERRUPT_COMPARISON.load(Acquire) as u64,
        STOP_COMPARE.load(Acquire),
    );
    assert_eq!(set.pending_leave(), Ok(Some(interrupted)));
    let charged = vacate_funded(units, room, set, fund, interrupted).unwrap();
    assert_eq!((charged.period, charged.occupancy), (period, interrupted));
    assert!(charged.evidence.minimum > Duration::ZERO && charged.spent > Duration::ZERO);
    assert_eq!(charged.excess, Duration::ZERO);
    assert_eq!(charged.free + charged.spent, Duration::from_millis(800));
    assert_eq!(units.lifecycle(unit), Ok(Lifecycle::Living));
    assert_eq!(set.pending_leave(), Ok(None));
    assert_eq!(
        vacate_funded(units, room, set, fund, interrupted),
        Err(charge::FundError::Execution(charge::Reason::Gone))
    );

    STOP_RELEASE.store(1, Release);
    STOP_PHASE.store(3, Release);
    let next = wait_offer();
    let completed = unsafe {
        enter_funded_peer(
            units,
            room,
            set,
            execution.terminal,
            fund,
            sign,
            kernel,
            target,
            next,
        )
    }
    .unwrap()
    .unwrap();
    observe(original, REPLACEMENT.0[0]);
    assert!(next.returned());
    assert_ne!(completed, interrupted);
    assert_eq!(completed.unit(), unit);
    assert_eq!(completed.admission(), interrupted.admission());
    assert_eq!(completed.processor(), interrupted.processor());
    assert_eq!(completed.participation(), interrupted.participation());
    assert_eq!(STOP_STARTED.load(Acquire), 1);
    assert_eq!(STOP_RETURNED.load(Acquire), 1);

    // Retry the first settlement while the same Unit's next Leave and
    // Meter receipts are pending. Neither receipt may be consumed.
    let (_, local) = set.resident_dispatcher().unwrap();
    assert_eq!(set.pending_leave(), Ok(Some(completed)));
    let measured = {
        let closed = local.accounting().closed(completed).unwrap();
        closed.receipt.evidence().unwrap()
    };
    assert_eq!(
        vacate_funded(units, room, set, fund, interrupted),
        Err(charge::FundError::Execution(charge::Reason::Gone))
    );
    let leave = local.stopped().unwrap();
    assert_eq!(leave.occupancy(), completed);
    assert!(leave.cooperative());

    let settled = vacate_funded(units, room, set, fund, completed).unwrap();
    assert_eq!(settled.evidence, measured);
    assert_eq!(set.pending_leave(), Ok(None));
    assert!(local.accounting().idle());
    assert_eq!((settled.period, settled.occupancy), (period, completed));
    assert_eq!(settled.excess, Duration::ZERO);
    assert_eq!(settled.spent, charged.spent + settled.evidence.maximum);
    assert_eq!(charged.free, settled.free + settled.evidence.maximum);
    ending::finish_end(units, room, unit).unwrap();
    assert_eq!(units.reap(unit), Ok(End::Returned { value: 0x752 }));
    STOP_PHASE.store(4, Release);
    metal::boot::treaty::write(
        "PASS funded T stop: exact timer trap on T, K restored before settlement, original frame resumed on fresh peer\n",
    );
}

#[inline(never)]
fn check_funded_user(
    execution: &'static Resident,
    kernel: &mut Custody<'_, '_>,
    target: Binding,
    permit: HoldingAccess<DeckPermit>,
    fund: limen_server::basis::room::FundId,
    sign: &limen_server::basis::sign::Sign<'_, 1, limen_server::basis::room::Occupancy>,
) {
    use core::time::Duration;
    use {
        limen_server::{
            basis::{cage::CloseProgress, unit::Lifecycle},
            cross::{
                founding::create_funded_user_peer,
                occupancy::charge::{self, entry::enter_funded_peer, settlement::vacate_funded},
            },
        },
        metal::processor::treaty::user::Image,
    };

    static USER_CAGE: CageStorage = CageStorage::new();
    static mut IMAGE: MaybeUninit<Image> = MaybeUninit::uninit();
    let (units, room, set) = (&execution.units, &execution.room, &execution.dispatchers);
    let home = kernel.execution_binding();
    let original = Context::current().unwrap();
    let cage = USER_CAGE.create().unwrap();
    let image = unsafe { (&mut *(&raw mut IMAGE)).write(super::user::funded_peer_image()) };
    let phase = super::user::published_doorbell_phase();
    phase.store(0, Release);

    let founding = wait_offer();
    let mut installed = unsafe { kernel.bind_successor(home, target, founding) }.unwrap();
    unsafe { installed.install() }.unwrap();
    assert_ne!(Context::current(), Some(original));
    let unit = unsafe {
        create_funded_user_peer(
            units,
            room,
            fund,
            image,
            cage.reference(),
            Duration::from_millis(10),
            home,
            target,
            permit,
            &installed,
        )
    }
    .unwrap();
    unsafe { installed.withdraw() }.unwrap();
    drop(installed);
    observe(original, REPLACEMENT.0[0]);
    admission::submit(units, room, unit).unwrap();
    STOP_PHASE.store(5, Release);

    let period = room.funded_period(set, fund).unwrap();
    let supervisor_interrupts = super::shared_stop::FUND_INTERRUPTS.load(Acquire);
    let busy = wait_offer();
    let interrupted = unsafe {
        enter_funded_peer(
            units,
            room,
            set,
            execution.terminal,
            fund,
            sign,
            kernel,
            target,
            busy,
        )
    }
    .unwrap()
    .unwrap();
    observe(original, REPLACEMENT.0[0]);
    assert!(busy.returned());
    assert_eq!(interrupted.unit(), unit);
    assert_eq!(phase.load(Acquire), 1);
    assert_eq!(
        super::shared_stop::FUND_INTERRUPTS.load(Acquire),
        supervisor_interrupts
    );
    assert_eq!(comparison(), u64::MAX);
    assert_eq!(set.pending_leave(), Ok(Some(interrupted)));
    let charged = vacate_funded(units, room, set, fund, interrupted).unwrap();
    assert_eq!((charged.occupancy, charged.period), (interrupted, period));
    assert!(charged.evidence.minimum > Duration::from_millis(80));
    assert_eq!(units.lifecycle(unit), Ok(Lifecycle::Living));
    assert_eq!(set.pending_leave(), Ok(None));

    // The restarted image would overwrite this release with 1 and wait again.
    phase.store(2, Release);
    STOP_PHASE.store(6, Release);
    let next = wait_offer();
    let completed = unsafe {
        enter_funded_peer(
            units,
            room,
            set,
            execution.terminal,
            fund,
            sign,
            kernel,
            target,
            next,
        )
    }
    .unwrap()
    .unwrap();
    observe(original, REPLACEMENT.0[0]);
    assert!(next.returned());
    assert_ne!(completed, interrupted);
    assert_eq!(completed.admission(), interrupted.admission());
    assert_eq!(
        vacate_funded(units, room, set, fund, interrupted),
        Err(charge::FundError::Execution(charge::Reason::Gone))
    );
    let finished = vacate_funded(units, room, set, fund, completed).unwrap();
    assert_eq!((finished.occupancy, finished.period), (completed, period));
    assert_eq!(finished.spent, charged.spent + finished.evidence.maximum);
    assert_eq!(charged.free, finished.free + finished.evidence.maximum);
    assert_eq!(finished.excess, Duration::ZERO);
    ending::finish_end(units, room, unit).unwrap();
    assert_eq!(units.reap(unit), Ok(End::Returned { value: 0x762 }));
    cage.begin_close().unwrap();
    assert!((0..16).any(|_| cage.advance_close(Fast).unwrap() == CloseProgress::Retired));
    STOP_PHASE.store(7, Release);
    metal::boot::treaty::write(
        "PASS funded T User: original Sstc in U, K restored before Charge, same User frame on fresh peer\n",
    );
}

unsafe extern "C" {
    static limen_peer_stop_span_start: u8;
    static limen_peer_stop_span_end: u8;
}

#[unsafe(naked)]
unsafe extern "C" fn wait_for_stop(_release: *const u64) -> u64 {
    core::arch::naked_asm!(
        "li a1, 0x752",
        ".global limen_peer_stop_span_start",
        "limen_peer_stop_span_start:",
        "csrsi sstatus, 2",
        "2: ld t0, 0(a0)",
        "beqz t0, 2b",
        "fence r, rw",
        "csrci sstatus, 2",
        ".global limen_peer_stop_span_end",
        "limen_peer_stop_span_end:",
        "mv a0, a1",
        "ret",
    );
}

fn work_until_stopped() -> u64 {
    let target = Context::from_bits(TARGET.load(Acquire)).unwrap();
    observe(target, WITNESS.0[0]);
    assert_eq!(STOP_STARTED.fetch_add(1, Release), 0);
    assert_eq!(smp::execution().dispatchers.pending_leave(), Ok(None));
    STOP_COMPARE.store(comparison(), Release);
    let marker = core::hint::black_box([FRAME_WORD; 8]);
    let result = unsafe { wait_for_stop(STOP_RELEASE.as_ptr()) };
    observe(target, WITNESS.0[0]);
    assert_eq!(core::hint::black_box(marker), [FRAME_WORD; 8]);
    assert_eq!(STOP_RETURNED.fetch_add(1, Release), 0);
    result
}

fn comparison() -> u64 {
    let count: u64;
    unsafe { asm!("csrr {}, 0x14d", out(reg) count, options(nostack, nomem)) };
    count
}

fn paid_work() -> u64 {
    let target = Context::from_bits(TARGET.load(Acquire)).unwrap();
    observe(target, WITNESS.0[0]);
    let status: usize;
    let start: u64;
    unsafe {
        asm!("csrr {}, sstatus", "rdtime {}", out(reg) status, out(reg) start, options(nostack, nomem))
    };
    assert_eq!(status & 2, 0, "interrupts stay masked on T");
    assert_eq!(smp::execution().dispatchers.pending_leave(), Ok(None));
    let original = comparison();
    assert!(original > start + 1000);
    let mut now: u64;
    loop {
        unsafe { asm!("rdtime {}", out(reg) now, options(nostack, nomem)) };
        if now >= start + 1000 {
            break;
        }
        core::hint::spin_loop();
    }
    assert_eq!(comparison(), original);
    FUNDED_COMPARE.store(original, Release);
    assert_eq!(FUNDED_RUNS.fetch_add(1, Release), 0);
    WITNESS.0[0]
}

#[inline(never)]
pub(super) fn run(execution: &'static Resident) {
    let Input {
        kernel,
        firmware,
        run,
        ..
    } = INPUT.acquire(|slot| slot.take().unwrap()).unwrap();
    let mut control = unsafe { admit_context(describe(&firmware)) }.unwrap();
    let mut kernel = unsafe { kernel.bind(&mut control, Fast) }
        .map_err(|(_, e)| e)
        .unwrap();
    unsafe { kernel.install() }.unwrap();
    drive(execution, &mut Predecessor::Usage(&mut kernel), run);
    unsafe { kernel.restore() }.unwrap();
    let kernel = kernel.detach(Fast).map_err(|(_, e)| e).unwrap();
    RETURNED
        .acquire(|slot| assert!(slot.replace(kernel).is_none()))
        .unwrap();
    assert_eq!(Context::current(), Some(Context::BARE));
}

enum Predecessor<'local, 'control, 'scope> {
    Usage(&'local mut Usage<'control, 'scope, CellPage>),
    Owned(&'local mut Custody<'control, 'scope>),
}

impl<'scope> Predecessor<'_, '_, 'scope> {
    fn prepare<'local>(
        &'local mut self,
        execution: &'static Resident,
        offered: &'static Peer,
    ) -> Result<Option<peer::PeerDispatch<'local, 'scope>>, occupancy::Error> {
        let (units, room, set) = (&execution.units, &execution.room, &execution.dispatchers);
        match self {
            Self::Usage(usage) => unsafe { peer::prepare(units, room, set, usage, offered) },
            Self::Owned(home) => {
                let binding = home.execution_binding();
                unsafe { peer::prepare_owned(units, room, set, home, binding, offered) }
            }
        }
    }
}

#[inline(never)]
fn drive(execution: &'static Resident, kernel: &mut Predecessor<'_, '_, '_>, run: Run) {
    let Run {
        kernel_satp,
        target_satp,
        binding,
        permit,
        founding,
    } = run;
    let original_stack = execution.dispatchers.resident_stack_range().unwrap();
    observe(kernel_satp, REPLACEMENT.0[0]);
    inspect_dispatcher(execution);
    let value = 0x53c6_2a87_4de1_b90bu64;
    let shared_word = &raw const value;
    if crate::HIGH_PEER_STACK {
        assert!(original_stack.contains(&shared_word.addr()));
    }
    let unit = {
        let mut target = match kernel {
            Predecessor::Usage(usage) => unsafe { founding.bind_over(usage) }.unwrap(),
            Predecessor::Owned(home) => {
                let original = home.execution_binding();
                assert!(matches!(
                    unsafe { home.bind_successor(binding, original, founding) },
                    Err(mapping::Error::Scope)
                ));
                assert!(matches!(
                    unsafe { home.bind_successor(original, original, founding) },
                    Err(mapping::Error::Scope)
                ));
                assert_eq!(Context::current(), Some(kernel_satp));
                unsafe { home.bind_successor(original, binding, founding) }.unwrap()
            }
        };
        unsafe { target.install() }.unwrap();
        observe(target_satp, WITNESS.0[0]);
        inspect_dispatcher(execution);
        if crate::HIGH_PEER_STACK {
            high_permissions();
            assert_eq!(
                unsafe { shared_word.read_volatile() },
                0x53c6_2a87_4de1_b90b
            );
            participation::attach_in(&execution.room, &execution.dispatchers, binding).unwrap();
        }
        let unit =
            unsafe { create_with_deck_permit(&execution.units, unit_body, binding, permit, None) }
                .unwrap();
        unsafe { target.withdraw() }.unwrap();
        observe(kernel_satp, REPLACEMENT.0[0]);
        unit
    };
    admission::submit(&execution.units, &execution.room, unit).unwrap();
    FOUNDED.store(1, Release);
    let units = &execution.units;
    let room = &execution.room;
    let set = &execution.dispatchers;

    // Even after a real target install, closing its exact Peer defeats the
    // final entry check. K must be restored before Room can recycle Ready.
    let closing = wait_offer();
    let mut withdrawn = kernel.prepare(execution, closing).unwrap().unwrap();
    let unused = withdrawn.occupancy();
    if crate::HIGH_PEER_STACK {
        // The real write has run, but the original LocalContext has not
        // confirmed it. Observing hardware here is not a settlement receipt.
        unsafe { withdrawn.issue_for_verification() }.unwrap();
        observe(target_satp, WITNESS.0[0]);
        inspect_dispatcher(execution);
        assert_eq!(unsafe { shared_word.read_volatile() }, value);
        assert_eq!(
            withdrawn.enter(execution.terminal),
            Err(occupancy::Error::Protection)
        );
        TARGET_ISSUED.store(1, Release);
        smp::await_condition(
            || CLOSED_WHILE_ISSUED.load(Acquire) == 1,
            "owner closed the original peer before readback",
        );
        assert!(!closing.returned());
        assert_eq!(
            withdrawn.install(),
            Err(metal::memory::mmu::treaty::SwitchError::Current)
        );
    } else {
        withdrawn.install().unwrap();
        observe(target_satp, WITNESS.0[0]);
        closing.close();
        assert_eq!(
            withdrawn.enter(execution.terminal),
            Err(occupancy::Error::Nest(mapping::Error::Shut))
        );
    }
    let mut withdrawn = match withdrawn.finish() {
        Err((occupancy::Error::Protection, original)) => original,
        _ => panic!("unentered target still owes restoration"),
    };
    assert_eq!(set.pending_leave(), Ok(None));
    assert_eq!(
        leave::vacate(units, room, set, unused),
        Err(occupancy::Error::Busy)
    );
    withdrawn.restore().unwrap();
    observe(kernel_satp, REPLACEMENT.0[0]);
    assert!(closing.returned());
    assert_eq!(set.resident_stack_range(), Ok(original_stack.clone()));
    assert_eq!(unsafe { shared_word.read_volatile() }, value);
    assert_eq!(withdrawn.finish().map_err(|(e, _)| e), Ok(None));
    assert_eq!(set.pending_leave(), Ok(None));
    assert_eq!(
        leave::vacate(units, room, set, unused),
        Err(occupancy::Error::Gone)
    );
    WITHDRAWN.store(1, Release);

    let offered = wait_offer();
    let mut duty = kernel.prepare(execution, offered).unwrap().unwrap();
    let occupancy = duty.occupancy();
    assert_eq!(occupancy.unit(), unit);
    assert_eq!(occupancy.admission(), unused.admission());
    assert_ne!(occupancy, unused);
    observe(kernel_satp, REPLACEMENT.0[0]);
    assert_eq!(
        duty.enter(execution.terminal),
        Err(occupancy::Error::Protection)
    );
    assert_eq!(
        prepared::withdraw(units, room, set, occupancy),
        Err(occupancy::Error::Gone)
    );
    assert_eq!(
        leave::vacate(units, room, set, occupancy),
        Err(occupancy::Error::Busy)
    );
    assert_eq!(RAN.load(Acquire), 0);

    duty.install().unwrap();
    observe(target_satp, WITNESS.0[0]);
    duty.enter(execution.terminal).unwrap();
    assert_eq!(set.resident_stack_range(), Ok(original_stack.clone()));
    assert_eq!(RAN.load(Acquire), 1);
    observe(target_satp, WITNESS.0[0]);
    assert_eq!(set.pending_leave(), Ok(None));
    assert_eq!(
        leave::vacate(units, room, set, occupancy),
        Err(occupancy::Error::Busy)
    );
    let mut duty = match duty.finish() {
        Err((occupancy::Error::Protection, original)) => original,
        _ => panic!("original Leave must stay retained until predecessor restoration"),
    };
    duty.restore().unwrap();
    observe(kernel_satp, REPLACEMENT.0[0]);
    assert_eq!(set.resident_stack_range(), Ok(original_stack.clone()));
    assert_eq!(duty.finish().map_err(|(e, _)| e), Ok(Some(occupancy)));
    assert_eq!(set.pending_leave(), Ok(Some(occupancy)));
    leave::vacate(units, room, set, occupancy).unwrap();
    assert_eq!(
        units.lifecycle(unit),
        Ok(limen_server::basis::unit::Lifecycle::Living)
    );
    assert_eq!(set.pending_leave(), Ok(None));
    assert!(matches!(
        kernel.prepare(execution, offered),
        Err(occupancy::Error::Nest(mapping::Error::Shut))
    ));
    YIELDED.store(1, Release);

    let next_offer = wait_offer();
    let mut resumed = kernel.prepare(execution, next_offer).unwrap().unwrap();
    let next = resumed.occupancy();
    assert_eq!(next.unit(), unit);
    assert_eq!(next.admission(), occupancy.admission());
    assert_ne!(next, occupancy);
    assert_eq!(
        leave::vacate(units, room, set, occupancy),
        Err(occupancy::Error::Gone)
    );
    observe(kernel_satp, REPLACEMENT.0[0]);
    resumed.install().unwrap();
    observe(target_satp, WITNESS.0[0]);
    resumed.enter(execution.terminal).unwrap();
    assert_eq!(RAN.load(Acquire), 2);
    assert_eq!(set.pending_leave(), Ok(None));
    assert_eq!(
        leave::vacate(units, room, set, next),
        Err(occupancy::Error::Busy)
    );
    resumed.restore().unwrap();
    observe(kernel_satp, REPLACEMENT.0[0]);
    assert_eq!(set.resident_stack_range(), Ok(original_stack));
    inspect_dispatcher(execution);
    assert_eq!(
        unsafe { shared_word.read_volatile() },
        0x53c6_2a87_4de1_b90b
    );
    assert_eq!(resumed.finish().map_err(|(e, _)| e), Ok(Some(next)));
    leave::vacate(units, room, set, next).unwrap();
    ending::finish_end(units, room, unit).unwrap();
    assert_eq!(
        units.reap(unit),
        Ok(End::Returned {
            value: WITNESS.0[0]
        })
    );
}
