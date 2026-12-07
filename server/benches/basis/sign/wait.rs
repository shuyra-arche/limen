//! Complete resident direct waits and local deadline-index operations.
//! No mock Tock, synthetic clock or fabricated Room departure.

use core::{
    fmt::Write,
    mem::{MaybeUninit, size_of},
    num::NonZeroUsize,
};
use guest::{Boot, bench, execution::Resident};
use limen_server::{
    basis::{
        copy::CopyWaits,
        room::{Admissions, Occupancy, Participants, Room},
        sign::{Sign, Tick, TickGrants, WaitOutcome, WaitResult},
        unit::{End, KernelProfile, Stacks, UnitId, UnitRecord},
    },
    cross::execution::{self, Current, KernelBinding, WaitSet, WaitSource},
    metal::{
        chrono::treaty::Clock,
        platform::boot::treaty::console,
        processor::treaty::{Dispatchers, RuntimeEntry, Stack},
        sync::treaty::TurnLock,
    },
    sign_cost::DeadlineProbe,
};

const WARMUP: usize = 64;
const ITERATIONS: usize = 128;
const SAMPLES: usize = 9;
const WIDE: usize = 32;

static SET: WaitSet<1, WIDE> = WaitSet::new();
static TICKS: [Tick<1>; WIDE] = [const { Tick::new() }; WIDE];
static mut STACKS: Stacks<1> = Stacks::new();
static mut WAIT_STACK: Stack<{ 32 * 1024 }> = Stack::new();
static mut RECORDS: [UnitRecord<KernelBinding>; 1] = [const { UnitRecord::EMPTY }; 1];
static mut ADMISSIONS: Admissions<1> = Admissions::new();
static mut PARTICIPANTS: Participants<1> = Participants::new();
static mut DISPATCHERS: Dispatchers<Occupancy, 1> = Dispatchers::new();
static mut RESIDENT: MaybeUninit<Resident> = MaybeUninit::uninit();
static mut ENTRY: MaybeUninit<RuntimeEntry<Initial>> = MaybeUninit::uninit();

#[derive(Clone, Copy)]
struct Case {
    count: usize,
    iterations: usize,
    blocked: bool,
}

static CASE: TurnLock<Option<Case>> = TurnLock::new(None);

struct Initial {
    resident: &'static Resident,
    clock: &'static Clock,
}

pub fn prepare(mut boot: Boot<'_>) -> ! {
    let clock = super::clock::admit(&boot);
    let stacks = unsafe { &mut *(&raw mut STACKS) };
    assert!(
        stacks
            .supply(0, unsafe { &mut *(&raw mut WAIT_STACK) })
            .is_ok()
    );
    let resident = Resident::new(
        boot.take_major().expect("original Major"),
        boot.terminal(),
        KernelProfile::Direct,
        stacks,
        unsafe { &mut *(&raw mut RECORDS) },
        unsafe { &mut *(&raw mut ADMISSIONS) },
        unsafe { &mut *(&raw mut PARTICIPANTS) },
        unsafe { &mut *(&raw mut DISPATCHERS) },
    )
    .map_err(|failure| failure.reason)
    .unwrap();
    let resident = unsafe { (&mut *(&raw mut RESIDENT)).write(resident) };
    let input = Initial { resident, clock };
    let entry = unsafe { (&mut *(&raw mut ENTRY)).write(RuntimeEntry::new(run, input)) };
    unsafe { resident.dispatchers.run(entry) }.expect("original dispatcher")
}

#[inline(never)]
fn listener(current: &mut Current) -> u64 {
    let case = CASE.acquire(|case| case.unwrap()).unwrap();
    let sources: [_; WIDE] = core::array::from_fn(|index| WaitSource::Tick(&TICKS[index]));
    for _ in 0..case.iterations {
        let original = current.occupancy().unwrap();
        let result = unsafe { current.wait_any(&SET, &sources[..case.count]) }.unwrap();
        assert_eq!(
            result,
            WaitResult {
                outcome: WaitOutcome::Event,
                source: Some((case.count - 1) as u8),
            }
        );
        if case.blocked {
            assert_ne!(current.occupancy().unwrap(), original);
            // Return control after checking this result, before the next Arm.
            current.yield_now().unwrap();
        } else {
            assert_eq!(current.occupancy().unwrap(), original);
        }
    }
    case.iterations as u64
}

fn dispatch(runtime: &'static Resident, unit: UnitId) -> Occupancy {
    let original = execution::enter(
        &runtime.units,
        &runtime.room,
        &runtime.dispatchers,
        runtime.terminal,
    )
    .unwrap()
    .expect("original ready Unit");
    assert_eq!(original.unit(), unit);
    assert_eq!(runtime.dispatchers.pending_leave(), Ok(Some(original)));
    original
}

fn vacate(runtime: &'static Resident, original: Occupancy) {
    execution::vacate(
        &runtime.units,
        &runtime.room,
        &runtime.dispatchers,
        original,
    )
    .unwrap();
}

fn complete_wait(runtime: &'static Resident, unit: UnitId, count: usize) {
    let original = dispatch(runtime, unit);
    vacate(runtime, original);
    TICKS[count - 1].raise().unwrap();
    let mut settled = false;
    // One pass sees the last source; the next can clean the losing sources.
    // The third pass is a strict diagnostic allowance, not an unbounded loop.
    for _ in 0..3 {
        let progress = execution::service_waits(
            &runtime.units,
            &runtime.room,
            &runtime.dispatchers,
            &SET,
            NonZeroUsize::new(count).unwrap(),
        )
        .unwrap();
        assert!(progress.settled <= 1);
        if progress.settled == 1 {
            settled = true;
            break;
        }
    }
    assert!(settled, "original Tock was not handed off");
    assert_eq!(TICKS[count - 1].lower(), Ok(true));
    let resumed = dispatch(runtime, unit);
    assert_eq!(resumed.admission(), original.admission());
    assert_ne!(resumed, original);
    vacate(runtime, resumed);
}

#[inline(never)]
fn batch(runtime: &'static Resident, clock: &Clock, case: Case) -> u64 {
    CASE.acquire(|state| assert!(state.replace(case).is_none()))
        .unwrap();
    let unit = unsafe { execution::create(&runtime.units, listener) }.unwrap();
    execution::submit(&runtime.units, &runtime.room, unit).unwrap();
    let elapsed = if case.blocked {
        let elapsed = bench::measure(clock, || {
            for _ in 0..case.iterations {
                complete_wait(runtime, unit, case.count);
            }
        });
        // The last yield returned a Ready Unit; finish its original entry
        // and reap outside the measured intervals.
        vacate(runtime, dispatch(runtime, unit));
        elapsed
    } else {
        TICKS[case.count - 1].raise().unwrap();
        let elapsed = bench::measure(clock, || {
            vacate(runtime, dispatch(runtime, unit));
        });
        assert_eq!(TICKS[case.count - 1].lower(), Ok(true));
        elapsed
    };
    execution::finish_end(&runtime.units, &runtime.room, unit).unwrap();
    assert_eq!(
        runtime.units.reap(unit),
        Ok(End::Returned {
            value: case.iterations as u64
        })
    );
    assert_eq!(
        execution::enter(
            &runtime.units,
            &runtime.room,
            &runtime.dispatchers,
            runtime.terminal
        ),
        Ok(None)
    );
    CASE.acquire(|state| assert!(state.take().is_some()))
        .unwrap();
    elapsed
}

fn waits(runtime: &'static Resident, clock: &Clock, count: usize, blocked: bool) -> [u64; SAMPLES] {
    batch(
        runtime,
        clock,
        Case {
            count,
            iterations: WARMUP,
            blocked,
        },
    );
    core::array::from_fn(|_| {
        batch(
            runtime,
            clock,
            Case {
                count,
                iterations: ITERATIONS,
                blocked,
            },
        )
    })
}

#[inline(never)]
fn deadlines(clock: &Clock, count: usize, due: bool) -> [u64; SAMPLES] {
    let mut probe = DeadlineProbe::new(clock);
    probe.fill(count);
    for _ in 0..WARMUP {
        probe.pair(due);
    }
    let elapsed = core::array::from_fn(|_| {
        bench::measure(clock, || {
            for _ in 0..ITERATIONS {
                probe.pair(due);
            }
        })
    });
    probe.clear();
    elapsed
}

fn layout() {
    let mut output = console().unwrap();
    for (name, bytes) in [
        ("Tick<1>", size_of::<Tick<1>>()),
        ("Tick<32>", size_of::<Tick<32>>()),
        ("TickGrants<4>", size_of::<TickGrants<4>>()),
        ("WaitSet<1,1>", size_of::<WaitSet<1, 1>>()),
        ("WaitSet<2,2>", size_of::<WaitSet<2, 2>>()),
        ("WaitSet<1,32>", size_of::<WaitSet<1, 32>>()),
        ("Sign<1>", size_of::<Sign<'static, 1, Occupancy>>()),
        ("Sign<32>", size_of::<Sign<'static, 32, Occupancy>>()),
        ("Room", size_of::<Room>()),
        ("Admissions<2>", size_of::<Admissions<2>>()),
        ("Occupancy", size_of::<Occupancy>()),
        ("CopyWaits<1>", size_of::<CopyWaits<1>>()),
    ] {
        writeln!(output, "layout,{name},bytes={bytes}").unwrap();
    }
}

fn run(initial: &'static Initial) -> ! {
    let runtime = initial.resident;
    let clock = initial.clock;
    execution::attach(&runtime.room, &runtime.dispatchers).unwrap();
    let stack = unsafe {
        super::stack::Watermark::paint(runtime.dispatchers.resident_stack_range().unwrap())
    };
    let elapsed = [
        waits(runtime, clock, 1, false),
        waits(runtime, clock, 8, false),
        waits(runtime, clock, WIDE, false),
        waits(runtime, clock, 1, true),
        waits(runtime, clock, 8, true),
        waits(runtime, clock, WIDE, true),
        deadlines(clock, 0, false),
        deadlines(clock, 31, false),
        deadlines(clock, 0, true),
        deadlines(clock, 31, true),
    ];
    let names = [
        "immediate-1",
        "immediate-8",
        "immediate-32",
        "wait-handoff-1",
        "wait-handoff-8",
        "wait-handoff-32",
        "deadline-withdraw-0",
        "deadline-withdraw-31",
        "deadline-due-0",
        "deadline-due-31",
    ];
    let series = core::array::from_fn::<_, 10, _>(|index| bench::Series {
        name: names[index],
        participants: 1,
        warmup_iterations: WARMUP,
        iterations: ITERATIONS,
        elapsed_ns: &elapsed[index],
    });
    layout();
    stack.report("sign-wait-dispatcher");
    bench::report(clock, &series);
    guest::finish()
}
