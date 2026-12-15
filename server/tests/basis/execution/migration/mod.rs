//! Cross-processor Unit migration and its firmware-specific admission.

use guest::LocalStorage;
#[cfg(not(target_arch = "x86_64"))]
use metal::processor::treaty::Startup;
#[cfg(target_arch = "x86_64")]
use metal_x86_64::interrupt::apic::Startup;
mod participation;
#[cfg(target_arch = "riscv64")]
mod sbi;
#[cfg(target_os = "uefi")]
mod uefi;
#[cfg(target_arch = "riscv64")]
pub use sbi::check;
#[cfg(target_os = "uefi")]
pub use uefi::{check, prepare};

use core::{
    hint::{black_box, spin_loop},
    mem::{MaybeUninit, size_of},
    ops::Range,
    ptr,
    sync::atomic::{
        AtomicUsize,
        Ordering::{Acquire, Relaxed, Release},
    },
};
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
use limen_server::cross::participation as room_participation;
use limen_server::cross::participation::Error as ParticipationError;
use limen_server::{
    basis::{
        room::{Admissions, Occupancy, Participants},
        unit::{End, Lifecycle, Stacks, UnitId, UnitRecord},
    },
    entry::boot::Boot,
};
use metal::boot::treaty as boot_diagnostic;
use metal::processor::treaty::{Dispatchers, RuntimeEntry, stack};
use {
    limen_server::utils::sync::treaty::Supply,
    metal::processor::treaty::{LaunchRecord, Stack, StartError},
};

#[cfg(target_arch = "aarch64")]
#[path = "../../../metal/processor/execution/registers/aarch64.rs"]
mod aarch64;
#[cfg(target_arch = "aarch64")]
use aarch64 as registers;
#[cfg(target_arch = "x86_64")]
#[path = "../../../metal/processor/execution/registers/x86_64.rs"]
mod x86_64;
#[cfg(target_arch = "x86_64")]
use x86_64 as registers;
#[cfg(target_arch = "riscv64")]
#[path = "../../../metal/processor/execution/registers/riscv64/mod.rs"]
mod riscv64;
#[cfg(target_arch = "riscv64")]
use riscv64 as registers;

type UnitStorage = [Stack<{ stack::UNIT }>; 2];
static mut UNIT_STORAGE: UnitStorage = [const { Stack::new() }; 2];
static mut STACKS: Stacks = Stacks::resident(unsafe { &mut *(&raw mut UNIT_STORAGE) });
static mut ADMISSIONS: Admissions<2> = Admissions::new();
static mut PARTICIPANTS: Participants<2> = Participants::new();
static mut DISPATCHERS: Dispatchers<Occupancy, 2> = Dispatchers::new();
static mut MAJOR_DISPATCHER: Stack<{ stack::DISPATCHER }> = Stack::new();
static mut RECORDS: [UnitRecord<KernelBinding>; 4] = [const { UnitRecord::EMPTY }; 4];
static mut EXECUTION: MaybeUninit<Resident> = MaybeUninit::uninit();
static mut MAJOR_RUNTIME: MaybeUninit<RuntimeEntry<Initial>> = MaybeUninit::uninit();
static mut LAUNCH: MaybeUninit<Launch> = MaybeUninit::uninit();
static MINOR_RUNTIME: RuntimeEntry<()> = RuntimeEntry::new(schedule_minor, ());
static MAJOR: AtomicUsize = AtomicUsize::new(usize::MAX);
static PEER: AtomicUsize = AtomicUsize::new(usize::MAX);
static MINOR_STACK: Stack<{ stack::DISPATCHER }> = Stack::new();
static MINOR_LOCAL: LocalStorage<5> = LocalStorage::with_idle(Supply::new());
static MINOR: LaunchRecord = LaunchRecord::new(&MINOR_STACK, &MINOR_LOCAL);
static OBSERVED: AtomicUsize = AtomicUsize::new(usize::MAX);

#[path = "../../../utils/sync/native.rs"]
mod synchronization;

struct Launch {
    execution: &'static Resident,
    observe: fn(&LaunchRecord, usize),
}
static PHASE: AtomicUsize = AtomicUsize::new(0);
static STEP: AtomicUsize = AtomicUsize::new(0);
static STACK: AtomicUsize = AtomicUsize::new(0);

fn wait(phase: usize) {
    while PHASE.load(Acquire) != phase {
        spin_loop();
    }
}

fn stack_address(value: &usize) -> usize {
    let address = ptr::from_ref(black_box(value)).addr();
    let base = (&raw const UNIT_STORAGE).addr();
    assert!((base..base + size_of::<UnitStorage>()).contains(&address));
    address
}

fn migratable(current: &mut Current) -> u64 {
    let value = black_box(0x1234_5678usize);
    let address = stack_address(&value);
    STACK.store(address, Relaxed);
    assert_eq!(current.processor(), MAJOR.load(Relaxed));
    assert_eq!(STEP.fetch_add(1, Relaxed), 0);
    participation::await_remote_close(current);
    let original = registers::control();
    #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
    let expected = {
        let changed = registers::rounding(original);
        registers::install(changed);
        assert_eq!(registers::control(), changed);
        changed
    };
    #[cfg(target_arch = "riscv64")]
    let expected = original;

    registers::verify(current);
    assert_eq!(current.processor(), PEER.load(Relaxed));
    assert_eq!(STEP.fetch_add(1, Relaxed), 1);
    assert_eq!(stack_address(&value), address);
    assert_eq!(registers::control(), expected);

    registers::verify(current);
    assert_eq!(current.processor(), MAJOR.load(Relaxed));
    assert_eq!(STEP.fetch_add(1, Relaxed), 2);
    assert_eq!(stack_address(&value), address);
    assert_eq!(registers::control(), expected);
    #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
    registers::install(original);
    black_box(value) as u64
}

fn never(_: &mut Current) -> u64 {
    panic!("cancelled Unit entered");
}

fn replacement(_: &mut Current) -> u64 {
    let value = black_box(41usize);
    assert!(stack_address(&value).abs_diff(STACK.load(Relaxed)) < 16 * 1024);
    value as u64
}

fn dispatch(execution: &'static Resident) -> Occupancy {
    loop {
        if let Some(occupancy) = occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
        )
        .expect("actual dispatch")
        {
            assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(occupancy)));
            return occupancy;
        }
        spin_loop();
    }
}

fn execution() -> &'static Resident {
    // The trusted platform initializes this before releasing the minor.
    unsafe { (&*(&raw const EXECUTION)).assume_init_ref() }
}

fn minor(processor: usize, argument: usize) -> ! {
    // Minor::start publishes the resident, immutable launch record.
    let launch = unsafe { &*ptr::with_exposed_provenance::<Launch>(argument) };
    let execution = launch.execution;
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
        room_participation::attach(&execution.room, &execution.dispatchers),
        Err(ParticipationError::Unsupported)
    );
    assert_eq!(processor, PEER.load(Relaxed));
    (launch.observe)(&MINOR, processor);
    synchronization::check();
    #[cfg(target_arch = "riscv64")]
    synchronization::check_enabled();
    execution.check_launch(&MINOR);
    unsafe { execution.dispatchers.run(&MINOR_RUNTIME) }.expect("resident dispatcher")
}

fn schedule_minor(_: &'static ()) -> ! {
    let execution = execution();
    execution.check_peer_dispatcher(&MINOR, PEER.load(Relaxed));
    assert_eq!(
        occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Err(OccupancyError::Unsupported)
    );
    room_participation::attach(&execution.room, &execution.dispatchers)
        .expect("attach actual minor processor");
    assert_eq!(
        room_participation::attach(&execution.room, &execution.dispatchers),
        Err(ParticipationError::Busy)
    );
    OBSERVED.store(PEER.load(Relaxed), Release);

    #[cfg(target_arch = "riscv64")]
    sbi::dispatch_notified(execution, PEER.load(Relaxed));

    participation::close_remote(execution);
    wait(1);
    // The original processor has not returned its occupation yet.
    assert_eq!(
        occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Ok(None)
    );
    PHASE.store(2, Release);
    wait(3);
    let control = registers::control();
    let receipt = dispatch(execution);
    assert_eq!(receipt.processor(), PEER.load(Relaxed));
    assert_eq!(registers::control(), control);
    occupancy_leave::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        receipt,
    )
    .expect("minor departure");
    PHASE.store(4, Release);
    #[cfg(target_arch = "riscv64")]
    {
        wait(5);
        let receipt = dispatch(execution);
        assert_eq!(receipt.processor(), PEER.load(Relaxed));
        assert_eq!(registers::control(), control);
        occupancy_leave::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            receipt,
        )
        .expect("minor extension departure");
        PHASE.store(6, Release);
    }
    loop {
        spin_loop();
    }
}

fn finish(execution: &Resident, unit: UnitId, receipt: Occupancy, value: u64) {
    assert_eq!(receipt.unit(), unit);
    assert_eq!(execution.units.lifecycle(unit), Ok(Lifecycle::Ending));
    assert_eq!(
        ending::finish_end(&execution.units, &execution.room, unit),
        Err(EndingError::Busy)
    );
    occupancy_leave::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        receipt,
    )
    .expect("matching terminal departure");
    ending::finish_end(&execution.units, &execution.room, unit).expect("closed admission");
    assert_eq!(execution.units.reap(unit), Ok(End::Returned { value }));
    assert_eq!(execution.units.lifecycle(unit), Err(UnitError::Gone));
}

fn run(
    mut boot: Boot<'_>,
    target: usize,
    mut startup: Startup,
    observe: fn(&LaunchRecord, usize),
    started: impl FnOnce(&Startup),
    complete: fn() -> !,
) -> ! {
    let major = boot.processor();
    assert_ne!(target, major);
    MAJOR.store(major, Relaxed);
    PEER.store(target, Relaxed);
    let major_stack = boot.stack_range();
    let dispatchers = unsafe { &mut *(&raw mut DISPATCHERS) };
    dispatchers
        .supply(0, unsafe { &mut *(&raw mut MAJOR_DISPATCHER) })
        .ok()
        .unwrap();
    assert!(dispatchers.supply_minor(1, &MINOR));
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
    .expect("native cooperative profile");
    let execution: &'static Resident = unsafe { (&mut *(&raw mut EXECUTION)).write(runtime) };
    let launch = unsafe { (&mut *(&raw mut LAUNCH)).write(Launch { execution, observe }) };
    let argument = ptr::from_ref(launch).expose_provenance();
    assert_eq!(
        unsafe { MINOR.start(major, minor, argument, &mut startup) },
        Err(StartError::Busy)
    );
    unsafe { MINOR.start(target, minor, argument, &mut startup) }.expect("minor startup");
    while OBSERVED.load(Acquire) != target {
        spin_loop();
    }
    assert!(MINOR.ready());
    started(&startup);
    assert_eq!(
        unsafe { MINOR.start(target, minor, argument, &mut startup) },
        Err(StartError::Busy)
    );

    #[cfg(target_arch = "riscv64")]
    sbi::submit_and_notify(&boot, execution, target);

    let initial = Initial {
        major,
        major_stack,
        complete,
    };
    let entry = unsafe {
        (&mut *(&raw mut MAJOR_RUNTIME)).write(RuntimeEntry::new(schedule_major, initial))
    };
    unsafe { execution.dispatchers.run(entry) }.expect("resident dispatcher")
}

struct Initial {
    major: usize,
    major_stack: Range<usize>,
    complete: fn() -> !,
}

fn schedule_major(initial: &'static Initial) -> ! {
    let execution = execution();
    let mark = black_box(0u8);
    let address = ptr::from_ref(black_box(&mark)).addr();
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
    room_participation::attach(&execution.room, &execution.dispatchers)
        .expect("attach actual boot processor");
    assert_eq!(
        room_participation::attach(&execution.room, &execution.dispatchers),
        Err(ParticipationError::Busy)
    );
    let major = initial.major;

    let idle = execution
        .room
        .observe_idle(&execution.dispatchers)
        .unwrap()
        .expect("initial queue empty");
    let unit =
        unsafe { limen_server::cross::founding::create_migratable(&execution.units, migratable) }
            .expect("migratable Unit");
    let dormant = unsafe { limen_server::cross::founding::create(&execution.units, never) }
        .expect("dormant Unit");
    ending::stop_dormant(&execution.units, &execution.room, dormant)
        .expect("cancel before admission");
    assert_eq!(
        admission::submit(&execution.units, &execution.room, dormant),
        Err(AdmissionError::UnitNotLive)
    );
    ending::finish_end(&execution.units, &execution.room, dormant).unwrap();
    assert_eq!(execution.units.reap(dormant), Ok(End::Cancelled));
    admission::submit(&execution.units, &execution.room, unit).unwrap();
    assert!(idle.changed());
    assert!(
        execution
            .room
            .observe_idle(&execution.dispatchers)
            .unwrap()
            .is_none()
    );

    let control = registers::control();
    let first = dispatch(execution);
    assert_eq!(first.unit(), unit);
    assert_eq!(first.processor(), major);
    assert_eq!(registers::control(), control);
    PHASE.store(1, Release);
    wait(2);
    participation::vacate_and_reattach(execution, first);
    PHASE.store(3, Release);
    wait(4);
    let last = dispatch(execution);
    assert_eq!(last.unit(), unit);
    assert_ne!(last, first);
    assert_ne!(last.participation(), first.participation());
    assert_eq!(last.admission(), first.admission());
    assert_eq!(last.processor(), major);
    assert_eq!(registers::control(), control);
    assert_eq!(
        occupancy_leave::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            first
        ),
        Err(OccupancyError::Gone)
    );
    assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(last)));
    finish(execution, unit, last, 0x1234_5678);
    assert_eq!(STEP.load(Relaxed), 3);

    let reused = unsafe { limen_server::cross::founding::create(&execution.units, replacement) }
        .expect("returned stack");
    assert_ne!(reused, unit);
    admission::submit(&execution.units, &execution.room, reused).unwrap();
    let receipt = dispatch(execution);
    finish(execution, reused, receipt, 41);
    #[cfg(target_arch = "riscv64")]
    {
        let extended = sbi::extension_unit(execution);
        let admission = admission::submit(&execution.units, &execution.room, extended).unwrap();
        let original = dispatch(execution);
        assert_eq!(original.unit(), extended);
        assert_eq!(original.processor(), major);
        occupancy_leave::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            original,
        )
        .unwrap();
        PHASE.store(5, Release);
        wait(6);
        let returned = dispatch(execution);
        assert_eq!(returned.admission(), admission);
        assert_ne!(returned, original);
        assert_eq!(returned.processor(), major);
        finish(execution, extended, returned, sbi::EXTENSION_RESULT);
        boot_diagnostic::write("PASS rv64-floating-migration harts=2 original-image=1 fcsr=1\n");
    }
    assert_eq!(
        occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Ok(None)
    );
    let idle = execution
        .room
        .observe_idle(&execution.dispatchers)
        .unwrap()
        .expect("queue drained");
    assert!(!idle.changed());
    boot_diagnostic::write(
        "PASS cooperative-execution processors=2 migrated=2 remote-detach=1 reattached=1 abi=1 control=1 cancelled=1 stale=1 reused=1\n",
    );
    (initial.complete)()
}
