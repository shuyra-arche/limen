//! Shared native witness for one paid remote Kernel Unit and its real Leave.
use super::{BASE, BYTES, MARK, VALUE, check_guard, native_root, stack_pointer};
use core::{
    mem::MaybeUninit,
    ptr,
    sync::atomic::{
        AtomicUsize,
        Ordering::{Acquire, Release},
    },
};
use {
    limen_server::{
        basis::{
            cage::{CageOwner, ObjectRoots},
            cell::table::CellPage,
            nest::{
                self, DeckClose, DeckPermit, DeckPublication, DeckStorage, LinkStorage,
                MemoStorage, NestClose, NestDestination, NestStorage, SpanStorage, ViewStorage,
            },
            pend::{HoldingAccess, HoldingSlot, RootSupply},
            room::{Admissions, Occupancy, Participants},
            unit::{End, Stacks, UnitRecord},
        },
        cross::{
            admission,
            continuation::{Current, KernelBinding, UnitPool, ending},
            custody::internal::{
                Binding, Custody, Effects, SharedAssociations, SharedPeers, Source,
            },
            founding::create_with_deck_permit,
            occupancy::{self, leave, peer},
            participation::{self, establishment::establish_in},
        },
        utils::sync::treaty::{TurnLock, TurnMode::Fast},
    },
    metal::{
        memory::mmu::{
            internal::{OwnedTable, Peer, Usage},
            table::TableId,
            treaty::Context,
        },
        processor::treaty::{
            DispatchSet, Dispatchers, InitialEntry, RuntimeEntry, Stack, Terminal,
        },
    },
};

type Anchor = (&'static OwnedTable<CellPage>, TableId);
const FRAME_WORD: u64 = 0x935f_74d2_10b3_9626;
static mut ROOTS: ObjectRoots<3> = ObjectRoots::new();
static CLOSE: NestClose = NestClose::with_roots(unsafe { &mut *(&raw mut ROOTS) });
static QUALIFICATION: nest::Qualification = nest::Qualification::new();
static SOURCE: Source = Source::new(&QUALIFICATION);
static DECK_CLOSE: DeckClose = DeckClose::new();
static HOLDING: HoldingSlot<DeckPermit> = HoldingSlot::new();
static mut EFFECTS: Effects<1> = Effects::new();
static mut SPANS: SpanStorage<1> = SpanStorage::new();
static mut MAPS: MemoStorage<1> = MemoStorage::new();
static mut VIEWS: ViewStorage<1> = ViewStorage::new();
static mut DECKS: DeckStorage<1> = DeckStorage::new();
static mut LINKS: LinkStorage<2> = LinkStorage::new();
static mut MEMBERS: nest::MemberStorage<1> = nest::MemberStorage::new();
static mut NEST: MaybeUninit<NestStorage> = MaybeUninit::uninit();
static mut PAID: SharedPeers<1> = SharedPeers::new();
static mut PENDING: MaybeUninit<Peer> = MaybeUninit::uninit();
static ISSUED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static WITHDRAWN: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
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
    kernel: Anchor,
    binding: Binding,
    permit: HoldingAccess<DeckPermit>,
    founding: &'static Peer,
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

fn offer(owner: &mut Custody<'_, '_>, slot: &'static mut MaybeUninit<Peer>) -> &'static Peer {
    let mut scratch = SharedAssociations::<2>::new();
    let plan = owner.prepare_shared_offer::<0, 1, _>(&mut scratch).unwrap();
    unsafe { owner.share_installed_deck::<0, 1, 3>(plan, uefi_fixture::target(), slot) }.unwrap()
}

pub(super) fn exercise(
    active: Usage<'static, 'static, CellPage>,
    cage: &CageOwner,
    funding: &super::pend::Funding<DeckPermit>,
    kernel: Anchor,
    major: InitialEntry,
    terminal: Terminal,
    report: fn(),
    retained: impl Fn(),
) -> ! {
    let target = native_root();
    TARGET.store(target as usize, Release);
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
    nest.track_members(unsafe { &mut *(&raw mut MEMBERS) })
        .unwrap();
    let destination = NestDestination::new(cage.directory(), &CLOSE);
    let publication = DeckPublication::new(RootSupply::new(funding.pend, &HOLDING), &DECK_CLOSE);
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
    static mut SECOND: metal::processor::treaty::Stack<
        { metal::processor::treaty::stack::DISPATCHER },
    > = metal::processor::treaty::Stack::new();
    dispatchers
        .supply(1, unsafe { &mut *(&raw mut SECOND) })
        .ok()
        .unwrap();
    dispatchers
        .supply(0, unsafe {
            &mut *ptr::with_exposed_provenance_mut::<Stack<BYTES>>(BASE)
        })
        .ok()
        .unwrap();
    let (units, room, set) = establish_in(
        major,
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
                    kernel,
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
    {
        let pending = offer(&mut owner, unsafe { &mut *(&raw mut PENDING) });
        OFFER
            .acquire(|slot| assert!(slot.replace(pending).is_none()))
            .unwrap();
        wait(|| ISSUED.load(Acquire));
        assert!(!pending.returned());
        assert_eq!(native_root(), target);
        retained();
        pending.close();
        wait(|| WITHDRAWN.load(Acquire));
        assert!(pending.returned());
        retained();
    }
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

    assert_eq!(native_root(), target);
    core::hint::black_box(&owner);
    report();
    guest::finish()
}

pub(super) fn anchor() -> Anchor {
    let mut anchor = None;
    wait(|| {
        anchor = INPUT
            .acquire(|input| input.as_ref().map(|i| i.kernel))
            .unwrap();
        anchor.is_some()
    });
    anchor.unwrap()
}

/// The original local installation remains at the dispatcher through Leave.
pub(super) unsafe fn run(kernel: Usage<'static, 'static, CellPage>, expected: Context) -> ! {
    unsafe { (&mut *(&raw mut KERNEL)).write(kernel) };
    unsafe { runtime().set.run_in_context(expected, &ENTRY) }.unwrap()
}

fn runtime() -> &'static Execution {
    unsafe { (&*(&raw const EXECUTION)).assume_init_ref() }
}

fn kernel_unit(current: &mut Current) -> u64 {
    assert_eq!(native_root(), TARGET.load(Acquire) as u64);
    assert_eq!(
        unsafe { ptr::with_exposed_provenance::<u64>(MARK).read_volatile() },
        VALUE
    );
    let mut frame = MaybeUninit::<u64>::uninit();
    let address = frame.as_mut_ptr();
    let base = CLIENT_BASE.load(Acquire);
    let range = base..base + CLIENT_BYTES;
    let sample = || {
        let sp = stack_pointer();
        assert!(range.contains(&sp));
        sp
    };
    assert!(range.contains(&address.addr()));
    let original_sp = sample();
    unsafe { address.write_volatile(FRAME_WORD) };
    let first = current.occupancy().unwrap();
    assert_eq!(RUNS.fetch_add(1, Release), 0);
    FRAME.store(address.addr(), Release);
    current.yield_now().unwrap();
    assert_eq!(sample(), original_sp);
    let second = current.occupancy().unwrap();
    assert_eq!(first.unit(), second.unit());
    assert_eq!(first.admission(), second.admission());
    assert_ne!(first, second);
    assert_eq!(address.addr(), FRAME.load(Acquire));
    assert_eq!(unsafe { address.read_volatile() }, FRAME_WORD);
    assert_eq!(native_root(), TARGET.load(Acquire) as u64);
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
    let k = native_root();
    let target = TARGET.load(Acquire) as u64;
    assert_ne!(k, target);
    assert!((BASE..BASE + BYTES).contains(&stack_pointer()));
    check_guard();
    let word = VALUE ^ FRAME_WORD;
    let saved = core::hint::black_box(&raw const word);
    assert!((BASE..BASE + BYTES).contains(&saved.addr()));
    let unit = {
        let mut founding = unsafe { input.founding.bind_over(&mut *kernel) }.unwrap();
        unsafe { founding.install() }.unwrap();
        assert_eq!(native_root(), target);
        participation::attach_in(room, set, input.binding).unwrap();
        let unit = unsafe {
            create_with_deck_permit(units, kernel_unit, input.binding, input.permit, None)
        }
        .unwrap();
        unsafe { founding.withdraw() }.unwrap();
        unit
    };
    assert_eq!(native_root(), k);
    admission::submit(units, room, unit).unwrap();
    STEP.store(1, Release);

    let unused = withdraw_unconfirmed(kernel, k, target, saved, word);

    for turn in 1..=2 {
        let offered = take(&OFFER);
        let mut duty = unsafe { peer::prepare(units, room, set, &mut *kernel, offered) }
            .unwrap()
            .unwrap();
        let occupancy = duty.occupancy();
        assert_eq!(occupancy.unit(), unit);
        {
            assert_eq!(occupancy.admission(), unused.admission());
            assert_ne!(occupancy, unused);
        }
        assert_eq!(native_root(), k);
        assert_eq!(duty.enter(*terminal), Err(occupancy::Error::Protection));
        duty.install().unwrap();
        assert_eq!(native_root(), target);
        check_guard();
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
        assert_eq!(native_root(), k);
        check_guard();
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

#[inline(never)]
fn withdraw_unconfirmed(
    kernel: &mut Usage<'_, 'static, CellPage>,
    k: u64,
    target: u64,
    saved: *const u64,
    frame: u64,
) -> Occupancy {
    use metal::{boot::treaty, memory::mmu::treaty::SwitchError};
    let Execution {
        units,
        room,
        set,
        terminal,
    } = runtime();
    let offered = take(&OFFER);
    let mut duty = unsafe { peer::prepare(units, room, set, kernel, offered) }
        .unwrap()
        .unwrap();
    let occupancy = duty.occupancy();
    assert_eq!(native_root(), k);
    assert_eq!(RUNS.load(Acquire), 0);
    // Issue the real native write while keeping the original LocalContext
    // pending. Separately observing the target register is not settlement.
    unsafe { duty.issue_for_verification() }.unwrap();
    assert_eq!(native_root(), target);
    check_guard();
    assert!((BASE..BASE + BYTES).contains(&stack_pointer()));
    assert_eq!(unsafe { saved.read_volatile() }, frame);
    assert_eq!(
        unsafe { ptr::with_exposed_provenance::<u64>(MARK).read_volatile() },
        VALUE
    );
    assert_eq!(duty.enter(*terminal), Err(occupancy::Error::Protection));
    ISSUED.store(true, Release);
    wait(|| offered.closing());
    assert!(!offered.returned());
    assert_eq!(duty.install(), Err(SwitchError::Current));
    assert_eq!(duty.enter(*terminal), Err(occupancy::Error::Protection));
    assert_eq!(native_root(), target);
    let mut duty = match duty.finish() {
        Err((occupancy::Error::Protection, original)) => original,
        _ => panic!("unconfirmed installation released its original occupancy"),
    };
    assert_eq!(duty.occupancy(), occupancy);
    assert_eq!(set.pending_leave(), Ok(None));
    assert_eq!(
        leave::vacate(units, room, set, occupancy),
        Err(occupancy::Error::Busy)
    );
    assert_eq!(RUNS.load(Acquire), 0);
    duty.restore().unwrap();
    assert_eq!(native_root(), k);
    check_guard();
    assert!((BASE..BASE + BYTES).contains(&stack_pointer()));
    assert_eq!(unsafe { saved.read_volatile() }, frame);
    assert!(offered.returned());
    assert_eq!(duty.finish().map_err(|(error, _)| error), Ok(None));
    assert_eq!(set.pending_leave(), Ok(None));
    assert_eq!(
        leave::vacate(units, room, set, occupancy),
        Err(occupancy::Error::Gone)
    );
    assert_eq!(RUNS.load(Acquire), 0);
    treaty::write(if cfg!(target_arch = "aarch64") {
        "PASS Arm written but unconfirmed Peer: real TTBR0, remote close, no Enter or Leave, original K and admission restored\n"
    } else {
        "PASS x86 written but unconfirmed Peer: real CR3, remote close, no Enter or Leave, original K and admission restored\n"
    });
    WITHDRAWN.store(true, Release);
    occupancy
}
