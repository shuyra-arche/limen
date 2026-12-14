//! One originally bound integer continuation, two distinct native dispatchers.
use super::*;
use core::{
    ops::Range,
    sync::atomic::{
        AtomicUsize,
        Ordering::{Acquire, Release},
    },
};
use guest::LocalStorage;
use guest::execution::Resident;
use {
    limen_server::{
        basis::{
            nest::DeckPermit,
            pend::HoldingAccess,
            room::{Admissions, Occupancy, Participants},
            unit::{End, Stacks, UnitRecord},
        },
        cross::{
            admission,
            continuation::{Current, KernelBinding, ending},
            custody::internal::{Binding, SharedAssociations, SharedPeers},
            founding::{self, create_migratable_in_context, create_with_context_permit},
            occupancy::{self, entry, leave, peer, prepared},
            participation::{self, establishment::establish_in},
        },
        utils::sync::treaty::{Supply, TurnLock},
    },
    metal::{
        boot::treaty::write,
        description::treaty::devicetree::DeviceTree,
        memory::mmu::{
            internal::{Peer, PeerSlots},
            treaty::{LocalContext, SwitchError},
        },
        processor::treaty::{Dispatchers, LaunchRecord, RiscvCpus, RuntimeEntry, Stack, Startup},
    },
    metal_riscv64::chrono::description::RiscvTimebase,
};

const STACK_BYTES: usize = 64 * 1024;
const STACK_BASE: usize = ALIAS as usize + 0x8_0000;
const STACK_STRIDE: usize = STACK_BYTES + PAGE as usize;
const WORD: u64 = 0x7b31_2b90_175c_66a3;

#[repr(C, align(4096))]
struct SharedStack(Stack<STACK_BYTES>);

static mut SHARED: [SharedStack; 2] = [const { SharedStack(Stack::new()) }; 2];
static mut STACK: Stack<{ 32 * 1024 }> = Stack::new();
static BOOT_STACKS: [Stack<{ 32 * 1024 }>; 2] = [const { Stack::new() }; 2];
static LOCALS: [LocalStorage<22>; 2] = [const { LocalStorage::with_idle(Supply::new()) }; 2];
static MINORS: [LaunchRecord; 2] = [
    LaunchRecord::new(&BOOT_STACKS[0], &LOCALS[0]),
    LaunchRecord::new(&BOOT_STACKS[1], &LOCALS[1]),
];

static mut PEERS: SharedPeers<2> = SharedPeers::new();
static mut FOREIGN_SLOT: MaybeUninit<Peer> = MaybeUninit::uninit();
static mut FOREIGN_SUPPLY: PeerSlots<1> = PeerSlots::new();
#[repr(usize)]
enum Offer {
    FoundA,
    FoundB,
    First,
    Closed,
    Retry,
    Last,
    Fixed,
    Refused,
    Paid,
}

static mut OFFERS: [MaybeUninit<Peer>; Offer::Paid as usize + 1] =
    [const { MaybeUninit::uninit() }; Offer::Paid as usize + 1];
static mut STACKS: Stacks<1> = Stacks::new();
static mut RECORDS: [UnitRecord<KernelBinding>; 1] = [const { UnitRecord::EMPTY }; 1];
static mut ADMISSIONS: Admissions<1> = Admissions::new();
static mut PARTICIPANTS: Participants<2> = Participants::new();
static mut DISPATCHERS: Dispatchers<Occupancy, 2> = Dispatchers::new();
static mut EXECUTION: MaybeUninit<Resident> = MaybeUninit::uninit();

struct Input {
    root: QualifiedRoot<CellPage>,
    firmware: Range<usize>,
    run: Run,
}

struct Run {
    kernel: Context,
    target: Context,
    binding: Binding,
    deck: nest::DeckId,
    permit: HoldingAccess<DeckPermit>,
    founding: &'static Peer,
    other: &'static Peer,
    processors: [usize; 2],
    timeout: u64,
}

struct Runtime {
    predecessor: Usage<'static, 'static, CellPage>,
    run: Run,
}
static INPUT: [TurnLock<Option<Input>>; 2] = [const { TurnLock::new(None) }; 2];
static mut RUNTIME: [MaybeUninit<Runtime>; 2] = [const { MaybeUninit::uninit() }; 2];
static mut CONTROL: [MaybeUninit<LocalContext<'static>>; 2] = [const { MaybeUninit::uninit() }; 2];
static ENTRY: [RuntimeEntry<usize>; 2] = [RuntimeEntry::new(run, 0), RuntimeEntry::new(run, 1)];
static DISPATCH: [TurnLock<Option<&'static Peer>>; 2] = [const { TurnLock::new(None) }; 2];
static ATTACHED: AtomicUsize = AtomicUsize::new(0);
static PUBLISHED: AtomicUsize = AtomicUsize::new(0);
static TRACE: AtomicUsize = AtomicUsize::new(0);
static PROGRESS: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Copy)]
#[repr(usize)]
enum Step {
    FirstYield = 1,
    NoEarlyNomination,
    FirstRestored,
    NoPrematureVacate,
    FirstVacated,
    PeerIssued,
    PeerClosed,
    PeerWithdrawn,
    PeerYielded,
    PeerEnded,
    FixedSubmitted,
    FixedRefused,
    FixedEnded,
}

impl Step {
    fn reached(self) -> bool {
        PROGRESS.load(Acquire) >= self as usize
    }

    fn complete(self) {
        let step = self as usize;
        PROGRESS
            .compare_exchange(step - 1, step, Release, Acquire)
            .unwrap();
    }
}
static FIRST: TurnLock<Option<Occupancy>> = TurnLock::new(None);
static CLIENT: AtomicUsize = AtomicUsize::new(0);

fn stack(index: usize) -> Range<usize> {
    let base = STACK_BASE + index * STACK_STRIDE;
    base..base + STACK_BYTES
}

pub(super) fn map_dispatchers(tree: &mut Tree<'_>, image: PhysicalRange, local: Option<usize>) {
    let start = (&raw mut SHARED).addr() as u64;
    let end = start + (2 * STACK_BYTES) as u64;
    assert!(start.is_multiple_of(PAGE));
    assert_eq!(size_of::<SharedStack>(), STACK_BYTES);
    assert!(image.covers(extent(start, end)));
    if image.start().get() < start {
        tree.identity(extent(image.start().get(), start), LeafAccess::ReadWrite);
    }
    if end < image.end().get() {
        tree.identity(extent(end, image.end().get()), LeafAccess::ReadWrite);
    }
    for index in 0..2 {
        if local.is_some_and(|local| index != local) {
            continue;
        }
        let high = stack(index).start as u64;
        let physical = start + index as u64 * STACK_BYTES as u64;
        for offset in (0..STACK_BYTES as u64).step_by(PAGE as usize) {
            tree.map(
                high + offset,
                PhysicalAddress::new(physical + offset),
                LeafAccess::ReadWrite,
            );
        }
        let guard = high - PAGE;
        let path = tree.find(0, guard).unwrap();
        let position = FORMAT.index(InternalAddress::new(guard), 0).unwrap();
        assert_eq!(read_private(path.store, path.id, position, Fast), Ok(0));
    }
}

fn wait(timeout: u64, label: &str, mut ready: impl FnMut() -> bool) {
    fn now() -> u64 {
        let time;
        unsafe { asm!("rdtime {}", out(reg) time, options(nostack, nomem)) };
        time
    }
    let start = now();
    while !ready() {
        assert!(now().wrapping_sub(start) < timeout, "{label}");
        core::hint::spin_loop();
    }
}

fn offer(owner: &mut Custody<'_, '_>, processor: usize, offer: Offer) -> &'static Peer {
    let mut scratch = SharedAssociations::<SHARE_ASSOCIATIONS>::new();
    let original = owner
        .prepare_shared_offer::<SHARE_VIEWS, SHARE_MEMBERS, _>(&mut scratch)
        .unwrap();
    let slot = unsafe {
        &mut *(&raw mut OFFERS)
            .cast::<MaybeUninit<Peer>>()
            .add(offer as usize)
    };
    unsafe {
        owner.share_installed_context::<SHARE_VIEWS, SHARE_MEMBERS, SHARE_TURNS>(
            original, processor, slot,
        )
    }
    .unwrap()
}

fn send(index: usize, peer: &'static Peer) {
    DISPATCH[index]
        .acquire(|slot| assert!(slot.replace(peer).is_none()))
        .unwrap();
}

fn receive(index: usize, timeout: u64) -> &'static Peer {
    let mut peer = None;
    wait(timeout, "original offered peer", || {
        peer = DISPATCH[index].acquire(|slot| slot.take()).unwrap();
        peer.is_some()
    });
    peer.unwrap()
}

pub(super) fn check(
    owner: &mut Custody<'_, '_>,
    tree: &Tree<'_>,
    boot: &mut Boot<'_>,
    range: PhysicalRange,
    permit: HoldingAccess<DeckPermit>,
) -> ! {
    let mut harts = (0..4).filter(|&hart| {
        hart != boot.processor()
            && boot
                .riscv_cpus()
                .cpu(hart as u64)
                .is_some_and(|cpu| cpu.enabled())
    });
    let processors = [harts.next().unwrap(), harts.next().unwrap()];
    let frequency = RiscvTimebase::describe(&boot.device_tree_description().unwrap())
        .unwrap()
        .unwrap();
    let timeout = u64::from(frequency.hertz()) * 15;
    let target = Context::current().unwrap();
    let binding = owner.execution_binding();
    let dispatchers = unsafe { &mut *(&raw mut DISPATCHERS) };
    for index in 0..2 {
        // T already maps these two ranges. Neither physical alias is writable
        // through any of the three roots, and each K maps just its own range.
        let stack = ptr::with_exposed_provenance_mut::<Stack<STACK_BYTES>>(stack(index).start);
        dispatchers
            .supply(index, unsafe { &mut *stack })
            .ok()
            .unwrap();
    }
    let stacks = unsafe { &mut *(&raw mut STACKS) };
    let client = unsafe { &mut *(&raw mut STACK) };
    CLIENT.store(client.range().start, Release);
    stacks.supply(0, client).ok().unwrap();
    let (units, room, dispatchers) = establish_in(
        boot.take_major().unwrap(),
        binding,
        stacks,
        unsafe { &mut *(&raw mut RECORDS) },
        unsafe { &mut *(&raw mut ADMISSIONS) },
        unsafe { &mut *(&raw mut PARTICIPANTS) },
        dispatchers,
    )
    .map_err(|e| e.reason)
    .unwrap();
    unsafe {
        (&raw mut EXECUTION).write(MaybeUninit::new(Resident {
            units,
            room,
            dispatchers,
            terminal: boot.terminal(),
        }))
    };
    owner
        .supply_shared_peers(unsafe { &mut *(&raw mut PEERS) })
        .ok()
        .unwrap();
    let founding = [
        offer(owner, processors[0], Offer::FoundA),
        offer(owner, processors[1], Offer::FoundB),
    ];
    let mut previous = target;
    for index in 0..2 {
        let mut local = Tree {
            first_slot: (index + 1) * CAPACITY,
            allowance: tree.allowance,
            handle: tree.handle,
            nodes: [None; CAPACITY],
            count: 0,
        };
        let node = prepare_tree(
            &mut local,
            boot,
            range,
            None,
            &REPLACEMENT,
            |tree, writable| {
                map_dispatchers(tree, writable, Some(index));
            },
        );
        let root = unsafe { QualifiedRoot::prepare(node.store, node.id, Fast) }.unwrap();
        let kernel =
            Context::paged(FORMAT, node.store.material(node.id).unwrap().1.start()).unwrap();
        assert_ne!(kernel, previous);
        assert_ne!(kernel, target);
        previous = kernel;
        INPUT[index]
            .acquire(|slot| {
                assert!(
                    slot.replace(Input {
                        root,
                        firmware: boot.device_tree().unwrap(),
                        run: Run {
                            kernel,
                            target,
                            binding,
                            deck: owner.context(),
                            permit,
                            founding: founding[index],
                            other: founding[1 - index],
                            processors,
                            timeout,
                        },
                    })
                    .is_none()
                )
            })
            .unwrap();
    }
    let hsm = boot
        .sbi_services()
        .hart_state_management()
        .unwrap()
        .unwrap();
    for index in 0..2 {
        unsafe { MINORS[index].start(processors[index], start, index, &mut Startup::Sbi(hsm)) }
            .unwrap();
        // Dispatcher positions are claimed in arrival order, not by hart id.
        wait(timeout, "designated dispatcher attached", || {
            ATTACHED.load(Acquire) > index
        });
        if index == 0 {
            // Do not race B's nonblocking attachment Turn against A's
            // founding Turn. B's published Peer is already the authority.
            wait(timeout, "original paired Unit published", || {
                PUBLISHED.load(Acquire) == 1
            });
        }
    }
    wait(timeout, "founding target peers returned", || {
        founding.into_iter().all(Peer::returned)
    });
    let first = offer(owner, processors[0], Offer::First);
    let closed = offer(owner, processors[1], Offer::Closed);
    send(0, first);
    send(1, closed);
    wait(timeout, "B issued its actual target write", || {
        Step::PeerIssued.reached()
    });
    assert!(first.returned());
    assert!(!closed.returned());
    assert_eq!(TRACE.load(Acquire), 1);
    assert_eq!(Context::current(), Some(target));
    closed.close();
    Step::PeerClosed.complete();
    wait(
        timeout,
        "B restored K and returned the unentered occupancy",
        || Step::PeerWithdrawn.reached(),
    );
    assert!(closed.returned());
    let retry = offer(owner, processors[1], Offer::Retry);
    send(1, retry);
    wait(timeout, "second hart yielded", || {
        Step::PeerYielded.reached()
    });
    assert!(retry.returned());
    let last = offer(owner, processors[1], Offer::Last);
    send(1, last);
    wait(timeout, "second hart ended", || Step::PeerEnded.reached());
    assert!(last.returned());
    // Old BindUnit is still fixed even after the two-hart profile ran.
    let fixed = offer(owner, processors[0], Offer::Fixed);
    send(0, fixed);
    wait(timeout, "delegated Unit ready", || {
        Step::FixedSubmitted.reached()
    });
    assert!(fixed.returned());
    let unrelated = offer(owner, processors[1], Offer::Refused);
    let paid = offer(owner, processors[0], Offer::Paid);
    send(1, unrelated);
    send(0, paid);
    wait(timeout, "delegated BindUnit still local", || {
        Step::FixedEnded.reached()
    });
    assert!(unrelated.returned() && paid.returned());
    assert_eq!(Context::current(), Some(target));
    write(
        "PASS paired refusal: foreign and stale peer rejected, real unconfirmed T closed, exact K restored before retry of original admission\n",
    );
    write(
        "PASS paired Unit: distinct harts and K roots, same T and original admission, no early nomination, original SP and frame, second-hart Yield and End, delegated BindUnit still fixed\n",
    );
    guest::finish()
}

fn start(processor: usize, index: usize) -> ! {
    let Input {
        root,
        firmware,
        run,
    } = INPUT[index].acquire(|slot| slot.take().unwrap()).unwrap();
    assert_eq!(processor, run.processors[index]);
    let bytes = unsafe { core::slice::from_raw_parts(firmware.start as *const u8, firmware.len()) };
    let dtb = DeviceTree::new(bytes).unwrap();
    let cpus = RiscvCpus::read(&dtb).unwrap().unwrap();
    let native = RiscvMmu::describe(&cpus.cpu(processor as u64).unwrap())
        .unwrap()
        .unwrap();
    let control = unsafe {
        (&mut *(&raw mut CONTROL)
            .cast::<MaybeUninit<LocalContext<'static>>>()
            .add(index))
            .write(admit_context(native).unwrap())
    };
    let expected = unsafe { control.prepare_context(run.kernel) }.unwrap();
    let mut predecessor = unsafe { root.bind(control, Fast) }
        .map_err(|(_, e)| e)
        .unwrap();
    unsafe { predecessor.install() }.unwrap();
    assert_eq!(Context::current(), Some(run.kernel));
    unsafe {
        (&raw mut RUNTIME)
            .cast::<MaybeUninit<Runtime>>()
            .add(index)
            .write(MaybeUninit::new(Runtime { predecessor, run }))
    };
    unsafe {
        execution()
            .dispatchers
            .run_in_context(expected, &ENTRY[index])
    }
    .unwrap()
}

fn execution() -> &'static Resident {
    unsafe { (&*(&raw const EXECUTION)).assume_init_ref() }
}

fn observe(context: Context, word: u64) {
    assert_eq!(Context::current(), Some(context));
    assert_eq!(unsafe { (ALIAS as *const u64).read_volatile() }, word);
}

#[inline(always)]
fn sp() -> usize {
    let value;
    unsafe { asm!("mv {}, sp", out(reg) value, options(nostack, nomem)) };
    value
}

fn body(current: &mut Current) -> u64 {
    let original = current.occupancy().unwrap();
    let initial_sp = sp();
    let frame = WORD;
    let frame = &raw const frame;
    let client = CLIENT.load(Acquire);
    let range = client..client + 32 * 1024;
    assert!(range.contains(&initial_sp) && range.contains(&frame.addr()));
    assert_eq!(TRACE.fetch_add(1, Release), 0);
    let target = Context::current().unwrap();
    observe(target, WITNESS.0[0]);

    current.yield_now().unwrap();

    let moved = current.occupancy().unwrap();
    assert_eq!(moved.unit(), original.unit());
    assert_eq!(moved.admission(), original.admission());
    assert_ne!(moved.processor(), original.processor());
    assert_ne!(moved.participation(), original.participation());
    assert_eq!(sp(), initial_sp);
    assert_eq!(unsafe { frame.read_volatile() }, WORD);
    observe(target, WITNESS.0[0]);
    assert_eq!(TRACE.fetch_add(1, Release), 1);

    current.yield_now().unwrap();

    let resumed = current.occupancy().unwrap();
    assert_eq!(resumed.unit(), moved.unit());
    assert_eq!(resumed.admission(), moved.admission());
    assert_eq!(resumed.participation(), moved.participation());
    assert_ne!(resumed, moved);
    assert_eq!(resumed.processor(), moved.processor());
    assert_eq!(sp(), initial_sp);
    assert_eq!(unsafe { frame.read_volatile() }, WORD);
    observe(target, WITNESS.0[0]);
    assert_eq!(TRACE.fetch_add(1, Release), 2);
    WORD
}

#[inline(never)]
fn run(index: &'static usize) -> ! {
    let index = *index;
    let Runtime {
        mut predecessor,
        run,
    } = unsafe {
        (&raw mut RUNTIME)
            .cast::<MaybeUninit<Runtime>>()
            .add(index)
            .read()
            .assume_init()
    };
    let Run {
        kernel,
        target,
        binding,
        deck,
        permit,
        founding,
        other,
        processors,
        timeout,
    } = run;
    let execution = execution();
    let units = &execution.units;
    let room = &execution.room;
    let set = &execution.dispatchers;
    assert_eq!(set.resident_stack_range(), Ok(stack(index)));
    let dispatcher_word = 0x13ba_91d9_049a_674fu64;
    let witness = &raw const dispatcher_word;
    assert!(stack(index).contains(&witness.addr()));
    observe(kernel, REPLACEMENT.0[0]);
    let foreign = if index == 0 {
        predecessor
            .supply_peer_slots(unsafe { &mut *(&raw mut FOREIGN_SUPPLY) })
            .ok()
            .unwrap();
        // This is a real offer for B from K_A, not a publication by T.
        // Never install it; the founding check must reject it as authority.
        Some(
            unsafe { predecessor.share_processor(processors[1], &mut *(&raw mut FOREIGN_SLOT)) }
                .unwrap(),
        )
    } else {
        None
    };
    let mut installed = unsafe { founding.bind_over(&mut predecessor) }.unwrap();
    unsafe { installed.install() }.unwrap();
    observe(target, WITNESS.0[0]);
    assert_eq!(unsafe { witness.read_volatile() }, dispatcher_word);
    participation::attach_in(room, set, binding).unwrap();
    ATTACHED.fetch_add(1, Release);
    if index == 0 {
        assert_eq!(
            unsafe { create_migratable_in_context(units, body, binding, founding) },
            Err(founding::Error::Nest(nest::Error::Scope))
        );
        let foreign = foreign.unwrap();
        assert!(!foreign.returned() && !foreign.closing());
        assert_eq!(
            unsafe { create_migratable_in_context(units, body, binding, foreign) },
            Err(founding::Error::Nest(nest::Error::Scope))
        );
        foreign.close();
        assert!(foreign.returned());
        let unit = unsafe { create_migratable_in_context(units, body, binding, other) }.unwrap();
        assert_eq!(units.context(unit), Ok(Some(deck)));
        admission::submit(units, room, unit).unwrap();
        // Even a confirmed T cannot bypass the predecessor duty.
        assert_eq!(
            entry::enter(units, room, set, execution.terminal),
            Err(occupancy::Error::Unsupported)
        );
        assert_eq!(
            prepared::prepare(units, room, set),
            Err(occupancy::Error::Unsupported)
        );
        assert_eq!(set.pending_leave(), Ok(None));
        unsafe { installed.withdraw() }.unwrap();
        PUBLISHED.store(1, Release);

        let initial = receive(index, timeout);
        let mut duty = unsafe { peer::prepare(units, room, set, &mut predecessor, initial) }
            .unwrap()
            .unwrap();
        let old = duty.occupancy();
        assert_eq!(old.unit(), unit);
        assert_eq!(old.processor(), processors[0]);
        duty.install().unwrap();
        observe(target, WITNESS.0[0]);
        duty.enter(execution.terminal).unwrap();
        assert_eq!(TRACE.load(Acquire), 1);
        assert_eq!(set.pending_leave(), Ok(None));
        assert!(!initial.returned());
        FIRST
            .acquire(|slot| assert!(slot.replace(old).is_none()))
            .unwrap();
        Step::FirstYield.complete();
        wait(
            timeout,
            "remote nomination refused with A retaining duty",
            || Step::NoEarlyNomination.reached(),
        );
        duty.restore().unwrap();
        observe(kernel, REPLACEMENT.0[0]);
        assert_eq!(unsafe { witness.read_volatile() }, dispatcher_word);
        assert_eq!(duty.finish().map_err(|(e, _)| e), Ok(Some(old)));
        assert_eq!(set.pending_leave(), Ok(Some(old)));
        Step::FirstRestored.complete();
        wait(timeout, "B cannot nominate before original Vacate", || {
            Step::NoPrematureVacate.reached()
        });
        leave::vacate(units, room, set, old).unwrap();
        Step::FirstVacated.complete();

        let original = receive(index, timeout);
        let mut installed = unsafe { original.bind_over(&mut predecessor) }.unwrap();
        unsafe { installed.install() }.unwrap();
        let fixed =
            unsafe { create_with_context_permit(units, |_| WORD, binding, permit, None) }.unwrap();
        unsafe { installed.withdraw() }.unwrap();
        admission::submit(units, room, fixed).unwrap();
        Step::FixedSubmitted.complete();
        wait(timeout, "B cannot nominate the fixed Unit", || {
            Step::FixedRefused.reached()
        });
        let offered = receive(index, timeout);
        let mut duty = unsafe { peer::prepare(units, room, set, &mut predecessor, offered) }
            .unwrap()
            .unwrap();
        let occupied = duty.occupancy();
        assert_eq!(occupied.unit(), fixed);
        assert_eq!(occupied.processor(), processors[0]);
        duty.install().unwrap();
        duty.enter(execution.terminal).unwrap();
        duty.restore().unwrap();
        assert_eq!(duty.finish().map_err(|(e, _)| e), Ok(Some(occupied)));
        leave::vacate(units, room, set, occupied).unwrap();
        ending::finish_end(units, room, fixed).unwrap();
        assert_eq!(units.reap(fixed), Ok(End::Returned { value: WORD }));
        Step::FixedEnded.complete();
    } else {
        assert_eq!(PUBLISHED.load(Acquire), 1);
        unsafe { installed.withdraw() }.unwrap();
        let offered = receive(index, timeout);
        wait(
            timeout,
            "first hart yielded but still owns original duty",
            || Step::FirstYield.reached(),
        );
        observe(kernel, REPLACEMENT.0[0]);
        assert!(
            unsafe { peer::prepare(units, room, set, &mut predecessor, offered) }
                .unwrap()
                .is_none()
        );
        assert!(!offered.returned());
        Step::NoEarlyNomination.complete();
        wait(
            timeout,
            "A restored original K but still owes Vacate",
            || Step::FirstRestored.reached(),
        );
        assert!(
            unsafe { peer::prepare(units, room, set, &mut predecessor, offered) }
                .unwrap()
                .is_none()
        );
        Step::NoPrematureVacate.complete();
        wait(timeout, "A restored its original K and vacated", || {
            Step::FirstVacated.reached()
        });
        let old = FIRST.acquire(|slot| slot.take().unwrap()).unwrap();
        // Even an original same-hart Peer is not a permit to reenter after
        // the founding installation was returned and its position recycled.
        assert!(founding.returned());
        assert!(matches!(
            unsafe { peer::prepare(units, room, set, &mut predecessor, founding) },
            Err(occupancy::Error::Nest(
                nest::Error::Scope | nest::Error::Shut
            ))
        ));
        observe(kernel, REPLACEMENT.0[0]);
        let mut rejected = unsafe { peer::prepare(units, room, set, &mut predecessor, offered) }
            .unwrap()
            .unwrap();
        let unused = rejected.occupancy();
        assert_eq!(unused.unit(), old.unit());
        assert_eq!(unused.admission(), old.admission());
        assert_eq!(unused.processor(), processors[1]);
        assert_eq!(
            rejected.enter(execution.terminal),
            Err(occupancy::Error::Protection)
        );
        unsafe { rejected.issue_for_verification() }.unwrap();
        observe(target, WITNESS.0[0]);
        assert_eq!(
            rejected.enter(execution.terminal),
            Err(occupancy::Error::Protection)
        );
        Step::PeerIssued.complete();
        wait(timeout, "publisher closed exact pending B peer", || {
            Step::PeerClosed.reached()
        });
        assert!(!offered.returned());
        assert_eq!(rejected.install(), Err(SwitchError::Current));
        let mut rejected = match rejected.finish() {
            Err((occupancy::Error::Protection, original)) => original,
            _ => panic!("unconfirmed target still owes original K restoration"),
        };
        assert_eq!(TRACE.load(Acquire), 1);
        assert_eq!(set.pending_leave(), Ok(None));
        assert_eq!(
            leave::vacate(units, room, set, unused),
            Err(occupancy::Error::Busy)
        );
        rejected.restore().unwrap();
        observe(kernel, REPLACEMENT.0[0]);
        assert!(offered.returned());
        assert_eq!(rejected.finish().map_err(|(e, _)| e), Ok(None));
        assert_eq!(set.pending_leave(), Ok(None));
        assert_eq!(
            leave::vacate(units, room, set, unused),
            Err(occupancy::Error::Gone)
        );
        assert_eq!(units.context(old.unit()), Ok(Some(deck)));
        Step::PeerWithdrawn.complete();
        for step in 0..2 {
            let offered = receive(index, timeout);
            let mut duty = unsafe { peer::prepare(units, room, set, &mut predecessor, offered) }
                .unwrap()
                .unwrap();
            let moved = duty.occupancy();
            assert_eq!(moved.unit(), old.unit());
            assert_eq!(moved.admission(), old.admission());
            assert_eq!(units.context(moved.unit()), Ok(Some(deck)));
            assert_eq!(moved.processor(), processors[1]);
            assert_ne!(moved, old);
            assert_ne!(moved, unused);
            duty.install().unwrap();
            observe(target, WITNESS.0[0]);
            duty.enter(execution.terminal).unwrap();
            assert_eq!(TRACE.load(Acquire), 2 + step);
            assert_eq!(set.pending_leave(), Ok(None));
            duty.restore().unwrap();
            observe(kernel, REPLACEMENT.0[0]);
            assert_eq!(unsafe { witness.read_volatile() }, dispatcher_word);
            assert_eq!(duty.finish().map_err(|(e, _)| e), Ok(Some(moved)));
            assert_eq!(
                leave::vacate(units, room, set, old),
                Err(occupancy::Error::Gone)
            );
            assert_eq!(set.pending_leave(), Ok(Some(moved)));
            leave::vacate(units, room, set, moved).unwrap();
            if step == 1 {
                ending::finish_end(units, room, moved.unit()).unwrap();
                assert_eq!(units.reap(moved.unit()), Ok(End::Returned { value: WORD }));
                Step::PeerEnded.complete();
            } else {
                Step::PeerYielded.complete();
            }
        }
        let offered = receive(index, timeout);
        assert!(Step::FixedSubmitted.reached());
        observe(kernel, REPLACEMENT.0[0]);
        assert!(
            unsafe { peer::prepare(units, room, set, &mut predecessor, offered) }
                .unwrap()
                .is_none()
        );
        let mut installed = unsafe { offered.bind_over(&mut predecessor) }.unwrap();
        unsafe { installed.withdraw() }.unwrap();
        Step::FixedRefused.complete();
    }
    loop {
        core::hint::black_box(&predecessor);
        core::hint::spin_loop();
    }
}
