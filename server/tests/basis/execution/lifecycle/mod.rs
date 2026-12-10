use guest::execution::Resident;
use limen_server;
use limen_server::basis::unit::Error as UnitError;
use limen_server::basis::unit::KernelProfile;
use limen_server::cross::admission as room_admission;
use limen_server::cross::admission::Error as AdmissionError;
use limen_server::cross::continuation::ending;
use limen_server::cross::continuation::ending::Error as EndingError;
use limen_server::cross::continuation::{Current, KernelBinding};
use limen_server::cross::founding::Error as FoundingError;
use limen_server::cross::occupancy::Error as OccupancyError;
use limen_server::cross::occupancy::entry as occupancy_entry;
use limen_server::cross::occupancy::leave as occupancy_leave;
use limen_server::cross::park as handoff;
use limen_server::cross::participation as room_participation;
use limen_server::cross::participation::Error as ParticipationError;
use limen_server::metal::platform::boot::treaty::write;
use limen_server::metal::processor::treaty::DispatchError;
use limen_server::metal::processor::treaty::RuntimeEntry;
#[cfg(target_arch = "riscv64")]
mod admission;
#[path = "../../unit/cage.rs"]
mod bound_cage;
#[cfg(target_arch = "riscv64")]
mod buddy;
#[path = "../../unit/cage_grant.rs"]
mod cage_grant;
#[path = "../../cage/material.rs"]
mod cage_material;
#[path = "../../unit/control.rs"]
mod control;
mod copy;
#[path = "../../copy/material.rs"]
mod copy_material;
#[path = "../../copy/bound_producer.rs"]
mod copy_producer;
#[path = "../../unit/creation.rs"]
mod creation;
#[cfg(target_arch = "riscv64")]
mod interrupt;
#[cfg(target_arch = "x86_64")]
#[path = "x86_interrupt.rs"]
mod interrupt;
#[path = "../../../entry/boot/material/memory.rs"]
mod memory;
mod memory_waits;
mod observation;
#[path = "../../room/participation.rs"]
mod participation;
#[path = "../../pend/material.rs"]
mod pend_material;
#[path = "../../unit/permits.rs"]
mod permits;
#[cfg(target_arch = "riscv64")]
mod pool;
#[cfg(target_arch = "riscv64")]
#[path = "../../../entry/boot/material/pool.rs"]
mod pool_material;
#[path = "../../copy/queue_material.rs"]
mod queue_material;
mod retirement;
#[path = "../../../../benches/metal/machine/stack.rs"]
mod stack;
#[path = "../../unit/supervision.rs"]
mod supervision;
#[path = "../tick.rs"]
mod tick;
#[path = "../../unit/derived.rs"]
mod unit_derived;
#[path = "../../unit/founding.rs"]
mod unit_founding;
#[path = "../../unit/material.rs"]
mod unit_material;
#[path = "../../unit/roots.rs"]
mod unit_roots;
#[cfg(target_os = "uefi")]
#[path = "../../../entry/boot/material/window.rs"]
mod window;
#[path = "../../room/withdrawal.rs"]
mod withdrawal;

use core::{
    fmt::Write,
    hint::black_box,
    mem::{MaybeUninit, size_of},
    ops::Range,
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};

use limen_server::{
    basis::{
        cage::{self, CageOwner, CageStorage, CloseProgress},
        room::{AdmissionId, Admissions, Occupancy, Participants},
        unit::{End, Lifecycle, Stacks, UnitId, UnitRecord},
    },
    entry::boot::Boot,
    metal::sync::treaty::TurnMode::Fast,
};

static mut STACKS: Stacks = Stacks::new();
// The delegated-creation witness includes protected source discovery and a
// compiler Debug frame that touches more than the 16 KiB default supply.
// Pay for the scenario in this trusted image, not in every resident Unit.
#[cfg(any(target_arch = "riscv64", target_arch = "x86_64"))]
const UNIT_STACK_BYTES: usize = 32 * 1024;
#[cfg(any(target_arch = "riscv64", target_arch = "x86_64"))]
static mut UNIT_STACKS: [limen_server::metal::processor::treaty::Stack<UNIT_STACK_BYTES>; 2] =
    [const { limen_server::metal::processor::treaty::Stack::new() }; 2];
static mut ADMISSIONS: Admissions<2> = Admissions::new();
static mut PARTICIPANTS: Participants<1> = Participants::new();
static mut DISPATCHERS: limen_server::metal::processor::treaty::Dispatchers<Occupancy, 1> =
    limen_server::metal::processor::treaty::Dispatchers::new();
static mut RECORDS: [UnitRecord<KernelBinding>; 4] = [const { UnitRecord::EMPTY }; 4];
static mut EXECUTION: MaybeUninit<Resident> = MaybeUninit::uninit();
static mut RUNTIME: MaybeUninit<RuntimeEntry<Initial>> = MaybeUninit::uninit();
static SEQUENCE: AtomicUsize = AtomicUsize::new(0);
static FIRST_STACK: AtomicUsize = AtomicUsize::new(0);
static SECOND_STACK: AtomicUsize = AtomicUsize::new(0);
static ROOT_SPACE: CageStorage = CageStorage::new();
static PEND_SPACE: CageStorage = CageStorage::new();

fn execution() -> &'static Resident {
    // The trusted platform initializes this once before entering any Unit.
    unsafe { (&*(&raw const EXECUTION)).assume_init_ref() }
}

// A diagnostic sample, not an assertion of remaining stack capacity. The
// enclosing storage ranges distinguish Unit and Dispatcher after relocation.
#[inline(never)]
fn trace_stack(stage: &str) {
    let mark = black_box(0usize);
    let sample = core::ptr::from_ref(black_box(&mark)).addr();
    if let Some(mut console) = limen_server::metal::platform::boot::treaty::console() {
        let _ = writeln!(console, "TRACE {stage} stack-sample={sample:#x}");
    }
}

#[inline(never)]
fn trace_storage() {
    #[cfg(target_arch = "riscv64")]
    let (units, unit_end) = {
        let start = (&raw const UNIT_STACKS).addr();
        (start, start + 2 * UNIT_STACK_BYTES)
    };
    #[cfg(not(target_arch = "riscv64"))]
    let (units, unit_end) = {
        let start = (&raw const STACKS).addr();
        (start, start + size_of::<Stacks>())
    };
    let dispatcher = (&raw const DISPATCHERS).addr();
    let dispatcher_end =
        dispatcher + size_of::<limen_server::metal::processor::treaty::Dispatchers<Occupancy, 1>>();
    let anchor = run_lifecycle as *const () as usize;
    if let Some(mut console) = limen_server::metal::platform::boot::treaty::console() {
        let _ = writeln!(
            console,
            "TRACE storage units={units:#x}..{unit_end:#x} dispatcher={dispatcher:#x}..{dispatcher_end:#x} anchor={anchor:#x}"
        );
    }
}

// Observe actual compiled resident supplies, not an estimate of their fields.
#[inline(never)]
fn trace_layout() {
    if let Some(mut console) = limen_server::metal::platform::boot::treaty::console() {
        for (name, bytes) in [
            ("Room", size_of::<limen_server::basis::room::Room>()),
            ("Admissions<2>", size_of::<Admissions<2>>()),
            ("Participants<1>", size_of::<Participants<1>>()),
            (
                "UnitRecord<KernelBinding>",
                size_of::<UnitRecord<KernelBinding>>(),
            ),
            (
                "UnitPool",
                size_of::<limen_server::cross::continuation::UnitPool>(),
            ),
            ("Occupancy", size_of::<Occupancy>()),
            (
                "CopyQueue<1>",
                size_of::<limen_server::basis::copy::Queue<1>>(),
            ),
            (
                "CopyQueue<2>",
                size_of::<limen_server::basis::copy::Queue<2>>(),
            ),
            (
                "CopyQueue<32>",
                size_of::<limen_server::basis::copy::Queue<32>>(),
            ),
            ("PullSlot", size_of::<limen_server::basis::copy::PullSlot>()),
            (
                "PayloadSlot",
                size_of::<limen_server::basis::copy::PayloadSlot>(),
            ),
            (
                "CopyWaits<1>",
                size_of::<limen_server::basis::copy::CopyWaits<1>>(),
            ),
            ("Tick<1>", size_of::<limen_server::basis::sign::Tick<1>>()),
            ("Tick<32>", size_of::<limen_server::basis::sign::Tick<32>>()),
            (
                "TickGrants<4>",
                size_of::<limen_server::basis::sign::TickGrants<4>>(),
            ),
            ("WaitSet<1,1>", size_of::<handoff::WaitSet<1, 1>>()),
            ("WaitSet<2,2>", size_of::<handoff::WaitSet<2, 2>>()),
            ("WaitSet<1,32>", size_of::<handoff::WaitSet<1, 32>>()),
            (
                "Sign<1>",
                size_of::<limen_server::basis::sign::Sign<'static, 1, Occupancy>>(),
            ),
            (
                "Sign<32>",
                size_of::<limen_server::basis::sign::Sign<'static, 32, Occupancy>>(),
            ),
        ] {
            let _ = writeln!(console, "layout,{name},bytes={bytes}");
        }
    }
}

#[cfg(any(target_arch = "riscv64", target_arch = "x86_64"))]
fn unit_stack(address: usize) -> Range<usize> {
    let start = (&raw const UNIT_STACKS).addr();
    let index = address.checked_sub(start).expect("supplied Unit stack") / UNIT_STACK_BYTES;
    assert!(index < 2);
    let base = start + index * UNIT_STACK_BYTES;
    base..base + UNIT_STACK_BYTES
}

fn stack_address(value: &usize) -> usize {
    let address = core::ptr::from_ref(black_box(value)).addr();
    #[cfg(any(target_arch = "riscv64", target_arch = "x86_64"))]
    let original = unit_stack(address);
    #[cfg(not(any(target_arch = "riscv64", target_arch = "x86_64")))]
    let original = {
        let base = (&raw const STACKS).addr();
        base..base + size_of::<Stacks>()
    };
    assert!(original.contains(&address));
    address
}

fn first(current: &mut Current) -> u64 {
    let local = black_box(0x1234_5678usize);
    assert_eq!(SEQUENCE.fetch_add(1, Relaxed), 0);
    FIRST_STACK.store(stack_address(&local), Relaxed);
    assert_eq!(current.cage().unwrap().unwrap().counts(), Ok((2, 0)));
    #[cfg(target_arch = "riscv64")]
    {
        buddy::check();
        pool::check();
    }
    assert_eq!(execution().dispatchers.pending_leave(), Ok(None));
    let still_running = current.occupancy().expect("original live occupancy");
    assert_eq!(
        occupancy_leave::vacate(
            &execution().units,
            &execution().room,
            &execution().dispatchers,
            still_running,
        ),
        Err(OccupancyError::Busy)
    );
    assert_eq!(current.occupancy(), Ok(still_running));
    assert_eq!(
        occupancy_entry::enter(
            &execution().units,
            &execution().room,
            &execution().dispatchers,
            execution().terminal
        ),
        Err(OccupancyError::Busy)
    );
    assert_eq!(
        ending::finish_end(&execution().units, &execution().room, current.id()),
        Err(EndingError::Busy)
    );
    #[cfg(any(target_arch = "riscv64", target_arch = "x86_64"))]
    {
        interrupt::receive(current.processor());
        assert_eq!(stack_address(&local), FIRST_STACK.load(Relaxed));
        assert_eq!(black_box(local), 0x1234_5678);
    }
    current.yield_now().expect("cooperative leave and reentry");
    assert_eq!(current.cage().unwrap().unwrap().counts(), Ok((1, 1)));
    assert_eq!(SEQUENCE.fetch_add(1, Relaxed), 2);
    assert_eq!(stack_address(&local), FIRST_STACK.load(Relaxed));
    assert_eq!(black_box(local), 0x1234_5678);
    local as u64
}

fn second(current: &mut Current) -> u64 {
    assert_eq!(current.cage().unwrap().unwrap().counts(), Ok((2, 0)));
    let turn = SEQUENCE.fetch_add(1, Relaxed);
    assert_eq!(turn, 1);
    let stack = stack_address(&turn);
    assert!(stack.abs_diff(FIRST_STACK.load(Relaxed)) >= 8 * 1024);
    SECOND_STACK.store(stack, Relaxed);
    41
}

fn run_replacement(_: &mut Current) -> u64 {
    let turn = SEQUENCE.fetch_add(1, Relaxed);
    assert_eq!(turn, 3);
    let stack = stack_address(&turn);
    assert!(stack.abs_diff(FIRST_STACK.load(Relaxed)) < 8 * 1024);
    assert!(stack.abs_diff(SECOND_STACK.load(Relaxed)) >= 8 * 1024);
    43
}

fn abandoned(_: &mut Current) -> u64 {
    panic!("stopped dormant Unit entered");
}

fn dispatch(unit: UnitId) -> Occupancy {
    let execution = execution();
    let occupancy = occupancy_entry::enter(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
    )
    .expect("dispatch")
    .expect("ready unit");
    assert_eq!(occupancy.unit(), unit);
    assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(occupancy)));
    assert_eq!(
        execution.dispatchers.pending_page_fault(occupancy),
        Ok(None)
    );
    occupancy
}

fn finish(unit: UnitId, occupancy: Occupancy, value: u64) {
    let execution = execution();
    assert_eq!(execution.units.lifecycle(unit), Ok(Lifecycle::Ending));
    assert_eq!(
        ending::finish_end(&execution.units, &execution.room, unit),
        Err(EndingError::Busy)
    );
    assert_eq!(execution.units.reap(unit), Err(UnitError::NotEnded));
    assert_eq!(
        occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Err(OccupancyError::Busy)
    );
    occupancy_leave::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        occupancy,
    )
    .expect("matching actual leave");
    assert_eq!(execution.dispatchers.pending_leave(), Ok(None));
    assert_eq!(execution.units.lifecycle(unit), Ok(Lifecycle::Ending));
    let cage = execution.units.cage(unit).unwrap();
    let retained = cage.map(|space| space.counts().unwrap());
    // Released admission is not permission to select a different End or
    // release the original binding before the terminal settlement commits.
    assert_eq!(
        ending::stop_dormant(&execution.units, &execution.room, unit),
        Err(EndingError::UnitNotLive)
    );
    assert!(execution.units.cage(unit).unwrap() == cage);
    assert_eq!(cage.map(|space| space.counts().unwrap()), retained);
    ending::finish_end(&execution.units, &execution.room, unit).expect("released admission");
    let end = End::Returned { value };
    assert_eq!(execution.units.lifecycle(unit), Ok(Lifecycle::Ended(end)));
    assert_eq!(
        ending::stop_dormant(&execution.units, &execution.room, unit),
        Err(EndingError::UnitNotLive)
    );
    assert_eq!(execution.units.lifecycle(unit), Ok(Lifecycle::Ended(end)));
    assert!(execution.units.cage(unit).unwrap().is_none());
    assert_eq!(
        ending::finish_end(&execution.units, &execution.room, unit),
        Ok(())
    );
}

#[cfg(target_os = "uefi")]
pub(crate) use retirement::prepare_uefi;

pub fn check(mut boot: Boot<'_>, complete: fn() -> !) -> ! {
    let major_stack = boot.stack_range();
    // Only the original Major executes on this stack. Its extent remains
    // resident until the dispatcher observes it after the one-way handoff.
    let major_watermark = unsafe { stack::Watermark::paint(major_stack.clone()) };
    #[cfg(target_arch = "riscv64")]
    pool::prepare(&boot);
    let scratch = retirement::prepare(&boot);
    // Each executable owns its resident supplies for exactly one admission.
    let stacks = unsafe { &mut *(&raw mut STACKS) };
    #[cfg(any(target_arch = "riscv64", target_arch = "x86_64"))]
    {
        let [first, second] = unsafe { &mut *(&raw mut UNIT_STACKS) };
        assert!(stacks.supply(0, first).is_ok());
        assert!(stacks.supply(1, second).is_ok());
    }
    let records = unsafe { &mut *(&raw mut RECORDS) };
    observation::supply(records);
    let admissions = unsafe { &mut *(&raw mut ADMISSIONS) };
    let participants = unsafe { &mut *(&raw mut PARTICIPANTS) };
    let dispatchers = unsafe { &mut *(&raw mut DISPATCHERS) };
    #[cfg(target_arch = "riscv64")]
    let runtime = {
        assert!(boot.processor() < 4, "unexpected QEMU boot processor");
        let failure = admission::reject_constructor(
            &mut boot,
            stacks,
            records,
            admissions,
            participants,
            dispatchers,
        );
        Resident::new(
            failure.major,
            boot.terminal(),
            KernelProfile::Direct,
            failure.stacks,
            failure.records,
            failure.admissions,
            failure.participants,
            failure.dispatchers,
        )
    };
    #[cfg(not(target_arch = "riscv64"))]
    let runtime = {
        let major = boot.take_major().expect("original native major relation");
        assert!(boot.take_major().is_none());
        Resident::new(
            major,
            boot.terminal(),
            KernelProfile::Direct,
            stacks,
            records,
            admissions,
            participants,
            dispatchers,
        )
    };
    let runtime = runtime
        .map_err(|failure| failure.reason)
        .expect("original handoff and independent supplies");
    unsafe { (&mut *(&raw mut EXECUTION)).write(runtime) };
    let execution = execution();
    assert_eq!(
        room_participation::attach(&execution.room, &execution.dispatchers),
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
    let empty = PEND_SPACE.create().unwrap();
    let seed = boot.take_root_cage_seed().expect("original root Cage seed");
    assert!(boot.take_root_cage_seed().is_none());
    let Err((seed, cage::Error::Installed)) = seed.publish(&PEND_SPACE) else {
        panic!("occupied namespace consumed the founding seed");
    };
    let root = seed
        .publish(&ROOT_SPACE)
        .map_err(|(_, error)| error)
        .unwrap();
    let old = empty.reference();
    assert_eq!(old.counts(), Ok((0, 0)));
    empty.begin_close().unwrap();
    for _ in 0..8 {
        assert_eq!(empty.advance_close(Fast), Ok(CloseProgress::Pending));
    }
    assert_eq!(empty.advance_close(Fast), Ok(CloseProgress::Retired));
    let space = PEND_SPACE.create().unwrap();
    let space_ref = space.reference();
    assert_ne!(space_ref.id(), old.id());
    assert_eq!(old.counts(), Err(cage::Error::Gone));
    let a = unsafe {
        limen_server::cross::founding::create_in_cage(&execution.units, first, space_ref)
    }
    .expect("first unit");
    let dormant = unsafe { limen_server::cross::founding::create(&execution.units, abandoned) }
        .expect("dormant unit");
    assert_eq!(
        unsafe {
            limen_server::cross::founding::create_in_cage(&execution.units, second, space_ref)
        },
        Err(FoundingError::Capacity)
    );
    assert_eq!(space_ref.counts(), Ok((1, 0)));
    assert_eq!(
        ending::finish_end(&execution.units, &execution.room, a),
        Err(EndingError::UnitNotEnding)
    );
    assert_eq!(execution.units.lifecycle(a), Ok(Lifecycle::Living));
    assert_eq!(space_ref.counts(), Ok((1, 0)));
    assert_eq!(
        occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Err(OccupancyError::Unsupported)
    );

    ending::stop_dormant(&execution.units, &execution.room, dormant)
        .expect("stop before admission");
    assert_eq!(execution.units.lifecycle(dormant), Ok(Lifecycle::Ending));
    assert_eq!(
        ending::stop_dormant(&execution.units, &execution.room, dormant),
        Ok(())
    );
    assert_eq!(
        room_admission::submit(&execution.units, &execution.room, dormant),
        Err(AdmissionError::UnitNotLive)
    );
    assert_eq!(execution.units.reap(dormant), Err(UnitError::NotEnded));
    assert_eq!(
        unsafe { limen_server::cross::founding::create(&execution.units, second) },
        Err(FoundingError::Capacity)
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
    ending::finish_end(&execution.units, &execution.room, dormant)
        .expect("finish without admission");
    assert_eq!(
        execution.units.lifecycle(dormant),
        Ok(Lifecycle::Ended(End::Cancelled))
    );
    // The original result remains live, but its stack is already reusable.
    let b = unsafe {
        limen_server::cross::founding::create_in_cage(&execution.units, second, space_ref)
    }
    .expect("reuse stack before Reap");
    assert_eq!(space_ref.counts(), Ok((2, 0)));
    assert_eq!(
        execution.units.lifecycle(dormant),
        Ok(Lifecycle::Ended(End::Cancelled))
    );
    assert_eq!(execution.units.reap(dormant), Ok(End::Cancelled));
    assert_ne!(dormant, b);
    assert_eq!(
        ending::stop_dormant(&execution.units, &execution.room, dormant),
        Err(EndingError::Gone)
    );
    assert_eq!(
        room_admission::submit(&execution.units, &execution.room, dormant),
        Err(AdmissionError::Gone)
    );
    let a_admission =
        room_admission::submit(&execution.units, &execution.room, a).expect("submit first");
    let b_admission =
        room_admission::submit(&execution.units, &execution.room, b).expect("submit second");
    assert_ne!(a_admission, b_admission);
    assert_eq!(
        room_admission::submit(&execution.units, &execution.room, a),
        Err(AdmissionError::Busy)
    );
    assert_eq!(
        ending::stop_dormant(&execution.units, &execution.room, a),
        Err(EndingError::Busy)
    );

    #[cfg(any(target_arch = "riscv64", target_arch = "x86_64"))]
    interrupt::install(&boot);

    let initial = Initial {
        root,
        scratch,
        major_stack,
        major_watermark,
        a,
        a_admission,
        b,
        b_admission,
        space,
        complete,
    };
    let entry = unsafe { (&mut *(&raw mut RUNTIME)).write(RuntimeEntry::new(schedule, initial)) };
    #[cfg(target_arch = "riscv64")]
    admission::reject_runtime(execution, entry);
    unsafe { execution.dispatchers.run(entry) }.expect("resident dispatcher")
}

struct Initial {
    root: CageOwner,
    scratch: &'static retirement::Scratch,
    major_stack: Range<usize>,
    major_watermark: stack::Watermark,
    a: UnitId,
    a_admission: AdmissionId,
    b: UnitId,
    b_admission: AdmissionId,
    space: CageOwner,
    complete: fn() -> !,
}

fn schedule(initial: &'static Initial) -> ! {
    let execution = execution();
    let mark = black_box(0u8);
    let address = core::ptr::from_ref(black_box(&mark)).addr();
    assert!(!initial.major_stack.contains(&address));
    // Observe the original Major before any retirement work and measure
    // this actual dispatcher, not the enclosing array of machine records.
    let range = execution.dispatchers.resident_stack_range().unwrap();
    assert!(range.contains(&address));
    let dispatcher_watermark = unsafe { stack::Watermark::paint(range) };
    initial.major_watermark.report("execution-lifecycle-major");
    let (allowance, region, physical, cell_supply, flat_supply) = initial.scratch.settle();
    trace_storage();
    trace_layout();
    run_lifecycle(execution, initial);
    trace_stack("lifecycle returned");
    memory_waits::check(
        execution,
        &allowance,
        physical,
        &initial.root,
        cell_supply.pend,
        flat_supply.pend,
    );
    flat_supply.finish();
    cell_supply.finish();
    pend_material::finish();
    allowance.shut(Some(region), Fast).unwrap();
    allowance.reclaim(Fast).ok().unwrap();
    dispatcher_watermark.report("execution-lifecycle-dispatcher");
    (initial.complete)()
}

#[inline(never)]
fn run_lifecycle(execution: &'static Resident, initial: &Initial) {
    assert_eq!(execution.dispatchers.pending_leave(), Ok(None));
    assert_eq!(
        occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Err(OccupancyError::Unsupported)
    );

    let entry = unsafe { (&*(&raw const RUNTIME)).assume_init_ref() };
    assert_eq!(
        unsafe { execution.dispatchers.run(entry) },
        Err(DispatchError::Bound)
    );
    room_participation::attach(&execution.room, &execution.dispatchers)
        .expect("attach from the runtime stack");
    assert_eq!(
        room_participation::attach(&execution.room, &execution.dispatchers),
        Err(ParticipationError::Busy)
    );

    let Initial {
        a,
        a_admission,
        b,
        b_admission,
        ..
    } = *initial;
    let space = &initial.space;
    #[cfg(target_arch = "riscv64")]
    admission::reject_dispatch(execution);

    let initial = dispatch(a);
    assert_eq!(initial.admission(), a_admission);
    assert_eq!(execution.units.lifecycle(a), Ok(Lifecycle::Living));
    assert_eq!(
        room_admission::withdraw_ready(&execution.units, &execution.room, a, a_admission),
        Err(AdmissionError::Busy)
    );
    participation::detach_after_leave(execution, initial);
    let a_admission = withdrawal::readmit_yielded(execution, initial);

    let leaving = dispatch(b);
    assert_eq!(leaving.admission(), b_admission);
    assert_eq!(
        occupancy_leave::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            initial
        ),
        Err(OccupancyError::Gone)
    );
    assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(leaving)));
    finish(b, leaving, 41);
    let space_ref = space.reference();
    assert_eq!(space_ref.counts(), Ok((1, 0)));
    let successor = space_ref
        .with_borrow(|| {
            space.begin_close().unwrap();
            let successor = PEND_SPACE.resume_close().unwrap().unwrap();
            for _ in 0..9 {
                assert_eq!(successor.advance_close(Fast), Ok(CloseProgress::Pending));
            }
            assert_eq!(
                unsafe {
                    limen_server::cross::founding::create_in_cage(
                        &execution.units,
                        run_replacement,
                        space_ref,
                    )
                },
                Err(FoundingError::Cage(cage::Error::Shutting)),
            );

            let resumed = dispatch(a);
            assert_ne!(resumed, initial);
            assert_eq!(resumed.admission(), a_admission);
            assert_eq!(
                occupancy_leave::vacate(
                    &execution.units,
                    &execution.room,
                    &execution.dispatchers,
                    initial
                ),
                Err(OccupancyError::Gone)
            );
            finish(a, resumed, 0x1234_5678);
            assert_eq!(space_ref.counts(), Ok((0, 1)));
            assert_eq!(successor.advance_close(Fast), Ok(CloseProgress::Pending));
            successor
        })
        .unwrap();
    for _ in 0..4 {
        assert_eq!(successor.advance_close(Fast), Ok(CloseProgress::Pending));
    }
    assert_eq!(successor.advance_close(Fast), Ok(CloseProgress::Retired));
    assert_eq!(space_ref.counts(), Err(cage::Error::Gone));
    write("PASS pendspace-binding zero=1 shared=2 one-exit=1 closing=1 last-borrow=1 stale=1\n");
    assert_eq!(execution.units.reap(b), Ok(End::Returned { value: 41 }));
    assert_eq!(execution.units.reap(b), Err(UnitError::Gone));
    assert_eq!(
        room_admission::submit(&execution.units, &execution.room, b),
        Err(AdmissionError::Gone)
    );

    // Only b's Unit slot is vacant. a's End remains observable while its
    // returned stack is selected for the replacement.
    let replacement =
        unsafe { limen_server::cross::founding::create(&execution.units, run_replacement) }
            .expect("reuse returned stack");
    assert_ne!(replacement, b);
    let replacement_admission =
        room_admission::submit(&execution.units, &execution.room, replacement)
            .expect("submit replacement");
    assert_ne!(replacement_admission, a_admission);
    assert_ne!(replacement_admission, b_admission);
    let replaced = dispatch(replacement);
    assert_eq!(replaced.admission(), replacement_admission);
    assert_eq!(
        occupancy_leave::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            leaving
        ),
        Err(OccupancyError::Gone)
    );
    assert_eq!(
        execution.units.lifecycle(a),
        Ok(Lifecycle::Ended(End::Returned { value: 0x1234_5678 }))
    );
    finish(replacement, replaced, 43);
    assert_eq!(
        execution.units.reap(a),
        Ok(End::Returned { value: 0x1234_5678 })
    );
    assert_eq!(
        execution.units.reap(replacement),
        Ok(End::Returned { value: 43 })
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
    creation::check(limen_server::metal::processor::treaty::ProcessorId::new(
        replaced.processor(),
    ));
    trace_stack("creation returned");
    copy_producer::check();
    trace_stack("Copy producer returned");
    queue_material::finish();
    copy_material::finish();
    trace_stack("Copy supply returned");
    permits::check();
    trace_stack("direct permits returned");
    control::check();
    trace_stack("control returned");
    supervision::check();
    trace_stack("supervision returned");
    bound_cage::check();
    trace_stack("bound Cage returned");
    cage_grant::check();
    cage_material::finish();
    trace_stack("Cage grants returned");
    assert_eq!(SEQUENCE.load(Relaxed), 4);
    tick::check();
    observation::check();
    unit_material::finish();

    #[cfg(target_arch = "riscv64")]
    write(concat!(
        "PASS kernel-execution stacks=2 resume=1 leave=4 ended=4 reuse=1 stale=1 busy=1",
        " rejected_before_occupy=1 dormant_reaped=1 buddy_edits=1 binding_returned=1 admission=1 occupied_irq=1\n",
    ));
    #[cfg(target_arch = "x86_64")]
    write(concat!(
        "PASS x86 kernel-execution occupied_irq=1 eoi=1 context_restored=1",
        " room_leave=4 reap=4 stale=1\n",
    ));
}
