use guest::LocalStorage;
use guest::execution::Resident;
use limen_server::basis::unit::Error as UnitError;
use limen_server::basis::unit::KernelProfile;
use limen_server::cross::admission;
use limen_server::cross::admission::Error as AdmissionError;
use limen_server::cross::continuation::ending;
use limen_server::cross::continuation::ending::Error as EndingError;
use limen_server::cross::continuation::{Current, KernelBinding};
use limen_server::cross::occupancy::Error as OccupancyError;

use limen_server::cross::occupancy::entry as occupancy_entry;
use limen_server::cross::occupancy::leave as occupancy_leave;
use limen_server::cross::participation;
use limen_server::cross::participation::Error as ParticipationError;
use metal::processor::treaty::DispatchError;
use metal::processor::treaty::{Dispatchers, RuntimeEntry, stack};
use {limen_server::utils::sync::treaty::Supply, metal::processor::treaty::Stack};
pub const MAJOR_BYTES: usize = 40 * 1024;
pub const MAJOR_NODES: usize = 5;
const MINOR_NODES: usize = 3;

use metal::processor::treaty::{LaunchRecord, StartError, Startup};
use metal::{boot::treaty::write, firmware::treaty::sbi::HartService};

use core::{
    fmt::{self, Write},
    hint::{black_box, spin_loop},
    mem::{MaybeUninit, size_of},
    ops::Range,
    sync::atomic::{
        AtomicU8, AtomicUsize,
        Ordering::{Acquire, Relaxed, Release},
    },
};
use limen_server::{
    basis::{
        room::{Admissions, Occupancy, Participants},
        unit::{End, Lifecycle, Stacks, UnitId, UnitRecord},
    },
    entry::boot::Boot,
};

#[path = "../../metal/processor/execution/registers/riscv64/switch.rs"]
mod registers;
#[path = "../../utils/sync/native_snapshot.rs"]
mod snapshot;
#[path = "../../utils/sync/turn/native.rs"]
mod turn;

use limen_server::utils::sync::treaty::TurnLock;
static LEAVE: TurnLock<()> = TurnLock::new(());

type UnitStorage = [Stack<{ stack::UNIT }>; 2];
static mut UNIT_STORAGE: UnitStorage = [const { Stack::new() }; 2];
static mut STACKS: Stacks = Stacks::resident(unsafe { &mut *(&raw mut UNIT_STORAGE) });
static mut ADMISSIONS: Admissions<2> = Admissions::new();
static mut PARTICIPANTS: Participants<3> = Participants::new();
static mut DISPATCHERS: Dispatchers<Occupancy, 3> = Dispatchers::new();
static mut MAJOR_DISPATCHER: Stack<{ stack::DISPATCHER }> = Stack::new();
static mut RECORDS: [UnitRecord<KernelBinding>; 4] = [const { UnitRecord::EMPTY }; 4];
static MINOR_STACK: Stack<{ stack::DISPATCHER }> = Stack::new();
static MINOR_LOCAL: LocalStorage<MINOR_NODES> = LocalStorage::with_idle(Supply::new());
static MINOR: LaunchRecord = LaunchRecord::new(&MINOR_STACK, &MINOR_LOCAL);
static THIRD_STACK: Stack<{ stack::DISPATCHER }> = Stack::new();
static THIRD_LOCAL: LocalStorage<5> = LocalStorage::with_idle(Supply::new());
static THIRD: LaunchRecord = LaunchRecord::new(&THIRD_STACK, &THIRD_LOCAL);
// The fourth hart must reach the capacity rejection without a dispatcher slot.
static FOURTH_STACK: Stack<{ 32 * 1024 }> = Stack::new();
static FOURTH_LOCAL: LocalStorage<5> = LocalStorage::with_idle(Supply::new());
static FOURTH: LaunchRecord = LaunchRecord::new(&FOURTH_STACK, &FOURTH_LOCAL);
static EXTRA: AtomicU8 = AtomicU8::new(0);
static mut EXECUTION: MaybeUninit<Resident> = MaybeUninit::uninit();
static mut MAJOR_RUNTIME: MaybeUninit<RuntimeEntry<Initial>> = MaybeUninit::uninit();
static MINOR_RUNTIME: RuntimeEntry<()> = RuntimeEntry::new(schedule_minor, ());
static mut THIRD_RUNTIME: MaybeUninit<RuntimeEntry<usize>> = MaybeUninit::uninit();
static FOURTH_RUNTIME: RuntimeEntry<()> = RuntimeEntry::new(unreachable_runtime, ());
static mut SCENARIO: MaybeUninit<Scenario> = MaybeUninit::uninit();
static mut PREVIOUS: MaybeUninit<Occupancy> = MaybeUninit::uninit();
static FIRST_STACK: AtomicUsize = AtomicUsize::new(0);

static OBSERVED: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Copy)]
struct Scenario {
    first: UnitId,
    major: usize,
    minor: usize,
}

#[repr(u8)]
enum Phase {
    AffinityChecked = 1,
    FirstRunning,
    BothRunning,
    FirstStopped,
    WithheldChecked,
    OldVacated,
    MigratedStopped,
    ReplayChecked,
    MigratedEnded,
}

static PHASE: AtomicU8 = AtomicU8::new(0);

fn publish(phase: Phase) {
    PHASE.store(phase as u8, Release);
}

fn wait(phase: Phase) {
    let phase = phase as u8;
    while PHASE.load(Acquire) < phase {
        spin_loop();
    }
}

fn scenario() -> Scenario {
    // Published by the first Unit's FirstRunning phase before the peer reads.
    unsafe { (&*(&raw const SCENARIO)).assume_init_read() }
}

fn stack_address(value: &usize) -> usize {
    let address = core::ptr::from_ref(black_box(value)).addr();
    let base = (&raw const UNIT_STORAGE).addr();
    assert!((base..base + size_of::<UnitStorage>()).contains(&address));
    address
}

fn first(current: &mut Current) -> u64 {
    let Scenario {
        first,
        major,
        minor,
    } = scenario();
    let local = black_box(0x1234_5678usize);
    assert_eq!(current.id(), first);
    assert_eq!(current.processor(), major);
    FIRST_STACK.store(stack_address(&local), Relaxed);
    observe(major);
    publish(Phase::FirstRunning);

    wait(Phase::BothRunning);
    let rejected = LEAVE
        .acquire(|_| current.yield_now())
        .expect("occupied Unit can acquire an ordinary Turn");
    assert_eq!(rejected, Err(OccupancyError::Protection));
    current
        .yield_now()
        .expect("leave with an independent Unit on the other processor");
    assert_eq!(current.id(), first);
    assert_eq!(current.processor(), minor);
    assert_eq!(stack_address(&local), FIRST_STACK.load(Relaxed));
    assert_eq!(black_box(local), 0x1234_5678);
    local as u64
}

fn second(current: &mut Current) -> u64 {
    let minor = scenario().minor;
    let local = black_box(41usize);
    assert_eq!(current.processor(), minor);
    assert!(stack_address(&local).abs_diff(FIRST_STACK.load(Relaxed)) >= 8 * 1024);
    observe(minor);
    publish(Phase::BothRunning);

    wait(Phase::FirstStopped);
    local as u64
}

fn pinned(current: &mut Current) -> u64 {
    assert_eq!(current.processor(), scenario().major);
    17
}

fn dispatch(execution: &'static Resident, unit: UnitId, processor: usize) -> Occupancy {
    let occupancy = occupancy_entry::enter(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
    )
    .expect("dispatch")
    .expect("ready unit");
    assert_eq!(occupancy.unit(), unit);
    assert_eq!(occupancy.processor(), processor);
    assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(occupancy)));
    occupancy
}

fn finish(execution: &Resident, receipt: Occupancy, value: u64) {
    let unit = receipt.unit();
    assert_eq!(execution.units.lifecycle(unit), Ok(Lifecycle::Ending));
    assert_eq!(
        ending::finish_end(&execution.units, &execution.room, unit),
        Err(EndingError::Busy)
    );
    assert_eq!(execution.units.reap(unit), Err(UnitError::NotEnded));
    occupancy_leave::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        receipt,
    )
    .expect("matching leave");
    ending::finish_end(&execution.units, &execution.room, unit).expect("released admission");
    assert_eq!(
        execution.units.lifecycle(unit),
        Ok(Lifecycle::Ended(End::Returned { value }))
    );
    assert_eq!(execution.units.reap(unit), Ok(End::Returned { value }));
}

fn launched(argument: usize) -> &'static Resident {
    // Boot's launch release covers the resident runtime initialization.
    unsafe { &*core::ptr::with_exposed_provenance::<Resident>(argument) }
}

fn execution() -> &'static Resident {
    // The launch records are published after this original initialization.
    unsafe { (&*(&raw const EXECUTION)).assume_init_ref() }
}

fn run_minor(_: usize, argument: usize) -> ! {
    let execution = launched(argument);
    assert_eq!(
        occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Err(OccupancyError::Unsupported)
    );
    execution.check_launch(&MINOR);
    unsafe { execution.dispatchers.run(&MINOR_RUNTIME) }.expect("resident dispatcher")
}

fn schedule_minor(_: &'static ()) -> ! {
    let execution = execution();
    execution.check_peer_dispatcher(&MINOR, scenario().minor);
    assert_eq!(
        occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Err(OccupancyError::Unsupported)
    );
    participation::attach(&execution.room, &execution.dispatchers)
        .expect("attach actual minor processor");
    assert_eq!(
        participation::attach(&execution.room, &execution.dispatchers),
        Err(ParticipationError::Busy)
    );

    turn::minor::<MINOR_NODES, { MINOR_NODES + 1 }, { MINOR_NODES - 1 }>();
    snapshot::observe();
    assert_eq!(
        occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Ok(None),
        "minor must reject the Ready Unit pinned to major"
    );
    publish(Phase::AffinityChecked);
    wait(Phase::FirstRunning);
    let Scenario { first, minor, .. } = scenario();
    assert_eq!(
        occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Ok(None)
    );
    assert_eq!(execution.units.lifecycle(first), Ok(Lifecycle::Living));
    assert_eq!(
        ending::finish_end(&execution.units, &execution.room, first),
        Err(EndingError::Busy)
    );
    assert_eq!(
        admission::submit(&execution.units, &execution.room, first),
        Err(AdmissionError::Busy)
    );

    let other = unsafe { limen_server::cross::founding::create(&execution.units, second) }
        .expect("create on minor");
    admission::submit(&execution.units, &execution.room, other).expect("admit on minor");
    finish(execution, dispatch(execution, other, minor), 41);
    // The original Unit left its stack. Its exact receipt remains unconsumed.
    assert_eq!(
        occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Ok(None)
    );
    assert_eq!(execution.dispatchers.pending_leave(), Ok(None));
    assert_eq!(
        ending::finish_end(&execution.units, &execution.room, first),
        Err(EndingError::Busy)
    );
    publish(Phase::WithheldChecked);

    wait(Phase::OldVacated);
    let migrated = dispatch(execution, first, minor);
    // The major wrote PREVIOUS once and published it in FirstStopped.
    let previous = unsafe { (&*(&raw const PREVIOUS)).assume_init_read() };
    assert_ne!(migrated, previous);
    assert_eq!(migrated.admission(), previous.admission());
    assert_eq!(
        occupancy_leave::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            previous
        ),
        Err(OccupancyError::Gone)
    );
    assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(migrated)));
    publish(Phase::MigratedStopped);

    wait(Phase::ReplayChecked);
    assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(migrated)));
    finish(execution, migrated, 0x1234_5678);
    publish(Phase::MigratedEnded);
    loop {
        spin_loop();
    }
}

fn run_third(processor: usize, argument: usize) -> ! {
    let execution = launched(argument);
    assert_eq!(
        occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Err(OccupancyError::Unsupported)
    );
    let entry = unsafe {
        (&mut *(&raw mut THIRD_RUNTIME)).write(RuntimeEntry::new(schedule_third, processor))
    };
    execution.check_launch(&THIRD);
    unsafe { execution.dispatchers.run(entry) }.expect("resident dispatcher")
}

fn schedule_third(&processor: &'static usize) -> ! {
    let execution = execution();
    execution.check_peer_dispatcher(&THIRD, processor);
    assert_eq!(
        occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Err(OccupancyError::Unsupported)
    );
    participation::attach(&execution.room, &execution.dispatchers)
        .expect("third supplied participation slot");
    observe(processor);
    assert_eq!(
        participation::attach(&execution.room, &execution.dispatchers),
        Err(ParticipationError::Busy)
    );

    let unit = unsafe {
        limen_server::cross::founding::create(&execution.units, |current| {
            current.processor() as u64
        })
    }
    .expect("create on third processor");
    admission::submit(&execution.units, &execution.room, unit).expect("admit on third processor");
    finish(
        execution,
        dispatch(execution, unit, processor),
        processor as u64,
    );
    EXTRA.store(1, Release);
    loop {
        spin_loop();
    }
}

fn unreachable_runtime(_: &'static ()) -> ! {
    panic!("fourth processor exceeded resident dispatcher capacity")
}

fn run_fourth(_: usize, argument: usize) -> ! {
    let execution = launched(argument);
    execution.check_launch(&FOURTH);
    assert_eq!(
        unsafe { execution.dispatchers.run(&FOURTH_RUNTIME) },
        Err(DispatchError::Capacity)
    );
    assert_eq!(
        participation::attach(&execution.room, &execution.dispatchers),
        Err(ParticipationError::Unsupported)
    );
    assert_eq!(
        occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Err(OccupancyError::Unsupported)
    );
    assert_eq!(
        execution.dispatchers.pending_leave(),
        Err(DispatchError::Unsupported)
    );
    EXTRA.store(2, Release);
    loop {
        spin_loop();
    }
}

pub fn check(mut boot: Boot<'_>, complete: fn() -> !) -> ! {
    assert_eq!(boot.stack_range().len(), MAJOR_BYTES);
    assert_eq!(MINOR.stack_range(), MINOR_STACK.range());
    assert!(
        boot.stack_range().end <= MINOR.stack_range().start
            || MINOR.stack_range().end <= boot.stack_range().start
    );
    let major = boot.processor();
    assert!(major < 4, "unexpected QEMU Boot processor");
    for processor in 0..4 {
        assert!(boot.riscv_cpus().cpu(processor).unwrap().enabled());
    }
    assert!(boot.riscv_cpus().cpu(4).is_none());
    let mut others = (0..4).filter(|&processor| processor != major);
    let minor_processor = others.next().unwrap();
    let third = others.next().unwrap();
    let fourth = others.next().unwrap();
    let service = boot
        .sbi_services()
        .hart_state_management()
        .unwrap()
        .expect("SBI HSM");
    let major_stack = boot.stack_range();
    let dispatchers = unsafe { &mut *(&raw mut DISPATCHERS) };
    dispatchers
        .supply(0, unsafe { &mut *(&raw mut MAJOR_DISPATCHER) })
        .ok()
        .unwrap();
    assert!(dispatchers.supply_minor(1, &MINOR));
    assert!(dispatchers.supply_minor(2, &THIRD));
    let runtime = Resident::new(
        boot.take_major().expect("original native major relation"),
        boot.terminal(),
        KernelProfile::Direct,
        unsafe { &mut *(&raw mut STACKS) },
        unsafe { &mut *(&raw mut RECORDS) },
        unsafe { &mut *(&raw mut ADMISSIONS) },
        unsafe { &mut *(&raw mut PARTICIPANTS) },
        dispatchers,
    )
    .map_err(|failure| failure.reason)
    .expect("Bare scalar execution");
    // The platform owns the resident objects and initializes them once.
    let execution: &'static Resident = unsafe { (&mut *(&raw mut EXECUTION)).write(runtime) };
    assert_eq!(
        participation::attach(&execution.room, &execution.dispatchers),
        Err(ParticipationError::Unsupported)
    );
    let initial = Initial {
        major_stack,
        major,
        minor_processor,
        third,
        fourth,
        service,
        complete,
    };
    let entry = unsafe {
        (&mut *(&raw mut MAJOR_RUNTIME)).write(RuntimeEntry::new(schedule_major, initial))
    };
    unsafe { execution.dispatchers.run(entry) }.expect("resident dispatcher")
}

struct Initial {
    major_stack: Range<usize>,
    major: usize,
    minor_processor: usize,
    third: usize,
    fourth: usize,
    service: HartService,
    complete: fn() -> !,
}

fn schedule_major(initial: &'static Initial) -> ! {
    let execution = execution();
    let mark = black_box(0u8);
    let address = core::ptr::from_ref(black_box(&mark)).addr();
    assert!(!initial.major_stack.contains(&address));
    assert_eq!(
        occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Err(OccupancyError::Unsupported)
    );
    participation::attach(&execution.room, &execution.dispatchers)
        .expect("attach actual boot processor");
    assert_eq!(
        participation::attach(&execution.room, &execution.dispatchers),
        Err(ParticipationError::Busy)
    );
    let Initial {
        major,
        minor_processor,
        third,
        fourth,
        service,
        complete,
        ..
    } = *initial;

    let argument = core::ptr::from_ref(execution).expose_provenance();
    // The continuation holds scalar locals, the Unit stack and shared fixture
    // state across Yield. It holds no processor-local resource.
    let a = unsafe { limen_server::cross::founding::create_migratable(&execution.units, first) }
        .expect("migratable Unit");
    let pinned = unsafe { limen_server::cross::founding::create(&execution.units, pinned) }
        .expect("create on major");
    admission::submit(&execution.units, &execution.room, pinned).expect("admit pinned Unit");
    assert!(matches!(
        unsafe { MINOR.start(8, run_minor, argument, &mut Startup::Sbi(service)) },
        Err(StartError::Rejected(_))
    ));
    unsafe {
        (&mut *(&raw mut SCENARIO)).write(Scenario {
            first: a,
            major,
            minor: minor_processor,
        });
        MINOR
            .start(
                minor_processor,
                run_minor,
                argument,
                &mut Startup::Sbi(service),
            )
            .expect("start actual minor processor");
    }
    turn::major::<MAJOR_NODES, { MAJOR_NODES + 1 }>();
    snapshot::publish();
    wait(Phase::AffinityChecked);
    finish(execution, dispatch(execution, pinned, major), 17);
    admission::submit(&execution.units, &execution.room, a).expect("admit migratable Unit");

    let previous = dispatch(execution, a, major);
    unsafe { (&mut *(&raw mut PREVIOUS)).write(previous) };
    publish(Phase::FirstStopped);
    wait(Phase::WithheldChecked);
    assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(previous)));
    occupancy_leave::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        previous,
    )
    .expect("major settles original Yield");
    publish(Phase::OldVacated);

    wait(Phase::MigratedStopped);
    assert_eq!(
        occupancy_leave::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            previous
        ),
        Err(OccupancyError::Gone)
    );
    assert_eq!(
        ending::finish_end(&execution.units, &execution.room, a),
        Err(EndingError::Busy)
    );
    assert_eq!(
        occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Ok(None)
    );
    publish(Phase::ReplayChecked);
    wait(Phase::MigratedEnded);
    assert_eq!(execution.units.lifecycle(a), Err(UnitError::Gone));
    assert_eq!(registers::migrations(), 1);

    // Three participants have independent machine records while the Unit
    // stack supply still has only two positions. The fourth actual entry
    // cannot publish a partial participation or a local dispatcher locator.
    unsafe { THIRD.start(third, run_third, argument, &mut Startup::Sbi(service)) }
        .expect("start third actual Hart");
    while EXTRA.load(Acquire) != 1 {
        spin_loop();
    }
    assert!(THIRD.ready());
    unsafe { FOURTH.start(fourth, run_fourth, argument, &mut Startup::Sbi(service)) }
        .expect("start fourth actual Hart");
    while EXTRA.load(Acquire) != 2 {
        spin_loop();
    }
    assert!(FOURTH.ready());

    assert_eq!(
        OBSERVED.load(Acquire),
        (1 << major) | (1 << minor_processor) | (1 << third)
    );
    write(
        "PASS kernel-execution-participants active=2 turn=1 snap=1 affinity=1 pending=1 migrated=1 registers=12 stale=1 ended=3 rollback=1 participants=3 capacity=1\n",
    );
    complete()
}

struct Console;

impl Write for Console {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        write(text);
        Ok(())
    }
}

fn observe(processor: usize) {
    assert!(processor < 4);
    let bit = 1 << processor;
    assert_eq!(OBSERVED.fetch_or(bit, Release) & bit, 0);
    let _ = writeln!(
        Console,
        "OBSERVED kernel-execution-participants processor={processor}"
    );
}
