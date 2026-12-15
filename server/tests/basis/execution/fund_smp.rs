//! Independent funded native stops on two actual processors of one Room.

use core::{
    arch::{asm, naked_asm},
    cell::UnsafeCell,
    hint::spin_loop,
    mem::MaybeUninit,
    num::NonZeroUsize,
    sync::atomic::{
        AtomicUsize,
        Ordering::{Acquire, Relaxed, Release},
    },
    time::Duration,
};
use guest::LocalStorage;
use guest::execution::Resident;
use limen_server::basis::room::{ChargeSettlement, PeriodRecord};
use limen_server::basis::unit::KernelProfile;
use limen_server::cross::admission;
use limen_server::cross::continuation::ending;
use limen_server::cross::continuation::{Current, KernelBinding};
use limen_server::cross::occupancy::charge;
use limen_server::cross::occupancy::charge::Reason as FundReason;
use limen_server::cross::occupancy::charge::entry as charge_entry;
use limen_server::cross::occupancy::charge::settlement as charge_settlement;
use limen_server::cross::park::deadline as funded_deadlines;
use limen_server::cross::participation;
use limen_server::cross::participation::Error as ParticipationError;
use limen_server::cross::participation::funded;
use limen_server::cross::{park::DeadlineProgress, park::Error};
use metal::processor::treaty::{RuntimeEntry, stack};

use {
    limen_server::{
        basis::{
            room::{Admissions, FundId, Occupancy, Participants},
            sign::Sign,
            unit::{End, Stacks, UnitRecord},
        },
        entry::{boot::Boot, hook::Binding},
        utils::sync::treaty::Supply,
    },
    metal::{
        boot::treaty::write,
        chrono::treaty::{LocalTiming, StopBounds, TimingBounds},
        description::treaty::devicetree::DeviceTree,
        interrupt::{
            treaty::reception::supervisor::{Error as ReceptionError, Reception, Supervisor},
            treaty::{AbsoluteTimer, StopSource, TimerEffect},
        },
        processor::{
            description::riscv64::{cpu::RiscvCpus, isa::RiscvIsa},
            treaty::{Dispatchers, Interrupt, LaunchRecord, RuntimeTrap, Sources, Stack, Startup},
        },
    },
    metal_riscv64::{
        chrono::{counter::Counter, description::RiscvTimebase},
        interrupt::timer::{Failure, Timer},
    },
};

#[path = "fund_retirement.rs"]
mod retire;
#[path = "../unit/standalone.rs"]
mod unit_material;

const CEILING: Duration = Duration::from_millis(1_200);
const STOP: StopBounds = StopBounds {
    elapsed: Duration::from_millis(500),
    charged: Duration::from_millis(500),
    start: Duration::from_millis(50),
};
const RETURNED: u64 = 47;

struct Local {
    processor: AtomicUsize,
    line: UnsafeCell<MaybeUninit<Reception>>,
    counter: UnsafeCell<MaybeUninit<Counter<'static>>>,
    sign: UnsafeCell<MaybeUninit<Sign<'static, 1, Occupancy>>>,
    timer: UnsafeCell<MaybeUninit<StopSource<Timer<'static>>>>,
    fund: UnsafeCell<MaybeUninit<FundId>>,
    closes: AtomicUsize,
    periods: UnsafeCell<[PeriodRecord; 1]>,
    first: UnsafeCell<MaybeUninit<Occupancy>>,
    ready: AtomicUsize,
    entered: AtomicUsize,
    overlap: AtomicUsize,
    spans: AtomicUsize,
    interrupts: AtomicUsize,
    stopped: AtomicUsize,
    finish: AtomicUsize,
    done: AtomicUsize,
}

// Each material is initialized and used only on its original processor.
// The other processor may read the immutable published references and
// exact stopped Occupancy after the corresponding release publication.
unsafe impl Sync for Local {}

impl Local {
    const fn new() -> Self {
        Self {
            processor: AtomicUsize::new(usize::MAX),
            line: UnsafeCell::new(MaybeUninit::uninit()),
            counter: UnsafeCell::new(MaybeUninit::uninit()),
            sign: UnsafeCell::new(MaybeUninit::uninit()),
            timer: UnsafeCell::new(MaybeUninit::uninit()),
            fund: UnsafeCell::new(MaybeUninit::uninit()),
            closes: AtomicUsize::new(0),
            periods: UnsafeCell::new([PeriodRecord::EMPTY]),
            first: UnsafeCell::new(MaybeUninit::uninit()),
            ready: AtomicUsize::new(0),
            entered: AtomicUsize::new(0),
            overlap: AtomicUsize::new(0),
            spans: AtomicUsize::new(0),
            interrupts: AtomicUsize::new(0),
            stopped: AtomicUsize::new(0),
            finish: AtomicUsize::new(0),
            done: AtomicUsize::new(0),
        }
    }

    fn fund(&'static self) -> FundId {
        assert_eq!(self.ready.load(Acquire), 1);
        unsafe { (&*self.fund.get()).assume_init_read() }
    }

    fn sign(&'static self) -> &'static Sign<'static, 1, Occupancy> {
        assert_eq!(self.ready.load(Acquire), 1);
        unsafe { (&*self.sign.get()).assume_init_ref() }
    }

    fn counter(&'static self) -> &'static Counter<'static> {
        assert_eq!(self.ready.load(Acquire), 1);
        unsafe { (&*self.counter.get()).assume_init_ref() }
    }

    fn first(&self) -> Occupancy {
        assert_eq!(self.stopped.load(Acquire), 1);
        unsafe { *(&*self.first.get()).assume_init_ref() }
    }
}

static LOCALS: [Local; 3] = [const { Local::new() }; 3];
static HOOKS: [Binding<usize>; 3] = [
    Binding::new(0, interrupt),
    Binding::new(1, interrupt),
    Binding::new(2, interrupt),
];
static VECTORS: [RuntimeTrap; 3] = [
    RuntimeTrap::new(HOOKS[0].entry(), Sources::Timer),
    RuntimeTrap::new(HOOKS[1].entry(), Sources::Timer),
    RuntimeTrap::new(HOOKS[2].entry(), Sources::Timer),
];
static MINOR_STACK: Stack<{ stack::DISPATCHER }> = Stack::new();
// Unit and Room, plus Holding, Node, Origin and shared Edge supply.
static MINOR_LOCAL: LocalStorage<6> = LocalStorage::with_idle(Supply::new());
static MINOR: LaunchRecord = LaunchRecord::new(&MINOR_STACK, &MINOR_LOCAL);
static LIMITED_STACK: Stack<{ stack::DISPATCHER }> = Stack::new();
static LIMITED_LOCAL: LocalStorage<2> = LocalStorage::with_idle(Supply::new());
static LIMITED: LaunchRecord = LaunchRecord::new(&LIMITED_STACK, &LIMITED_LOCAL);
static SETTLEMENT_REJECTED: AtomicUsize = AtomicUsize::new(0);

static mut TREE: [u8; 64 * 1024] = [0; 64 * 1024];
static mut DESCRIPTION: MaybeUninit<DeviceTree<'static>> = MaybeUninit::uninit();
static mut STACKS: Stacks<4> = {
    use metal::processor::treaty::{Stack, stack};
    static mut STORAGE: [Stack<{ stack::UNIT }>; 4] = [const { Stack::new() }; 4];
    Stacks::resident(unsafe { &mut *(&raw mut STORAGE) })
};
static mut RECORDS: [UnitRecord<KernelBinding>; 4] = [const { UnitRecord::EMPTY }; 4];
static mut ADMISSIONS: Admissions<4> = Admissions::new();
static mut PARTICIPANTS: Participants<3> = Participants::new();
static mut DISPATCHERS: Dispatchers<Occupancy, 3> = Dispatchers::new();
static mut MAJOR_DISPATCHER: Stack<{ stack::DISPATCHER }> = Stack::new();
static mut EXECUTION: MaybeUninit<Resident> = MaybeUninit::uninit();
static mut MAJOR_RUNTIME: MaybeUninit<RuntimeEntry<fn() -> !>> = MaybeUninit::uninit();
static MINOR_RUNTIME: RuntimeEntry<()> = RuntimeEntry::new(schedule_minor, ());
static LIMITED_RUNTIME: RuntimeEntry<()> = RuntimeEntry::new(reject_attachment, ());

unsafe extern "C" {
    static limen_test_shared_fund_begin: u8;
    static limen_test_shared_fund_end: u8;
}

pub(crate) fn check(mut boot: Boot<'_>, complete: fn() -> !) -> ! {
    unit_material::prepare(&boot);
    let major = boot.processor();
    let mut peers = (0..3)
        .filter(|processor| *processor != major)
        .filter(|processor| {
            boot.riscv_cpus()
                .cpu(*processor as u64)
                .is_some_and(|cpu| cpu.enabled())
        });
    let peer = peers.next().expect("actual second processor");
    let limited = peers.next().expect("actual third processor");
    LOCALS[0].processor.store(major, Relaxed);
    LOCALS[1].processor.store(peer, Relaxed);
    LOCALS[2].processor.store(limited, Relaxed);
    let description = boot.device_tree_description().unwrap();
    let bytes = description.bytes();
    let tree = unsafe { &mut *(&raw mut TREE) };
    let retained = tree.get_mut(..bytes.len()).expect("firmware extent");
    retained.copy_from_slice(bytes);
    let retained = DeviceTree::new(retained).unwrap();
    unsafe { (&mut *(&raw mut DESCRIPTION)).write(retained) };

    let line = Supervisor::take().expect("original major delivery").timer;
    assert_eq!(line.hart(), major as u64);
    assert!(matches!(Supervisor::take(), Err(ReceptionError::Busy)));
    unsafe { (&mut *LOCALS[0].line.get()).write(line) };
    let dispatchers = unsafe { &mut *(&raw mut DISPATCHERS) };
    dispatchers
        .supply(0, unsafe { &mut *(&raw mut MAJOR_DISPATCHER) })
        .ok()
        .unwrap();
    assert!(dispatchers.supply_minor(1, &MINOR));
    assert!(dispatchers.supply_minor(2, &LIMITED));
    let execution = Resident::new(
        boot.take_major().unwrap(),
        boot.terminal(),
        KernelProfile::Direct,
        unsafe { &mut *(&raw mut STACKS) },
        unsafe { &mut *(&raw mut RECORDS) },
        unsafe { &mut *(&raw mut ADMISSIONS) },
        unsafe { &mut *(&raw mut PARTICIPANTS) },
        dispatchers,
    )
    .map_err(|failure| failure.reason)
    .unwrap();
    let execution = unsafe { (&mut *(&raw mut EXECUTION)).write(execution) };
    let mut startup = Startup::Sbi(
        boot.sbi_services()
            .hart_state_management()
            .unwrap()
            .unwrap(),
    );
    unsafe { MINOR.start(peer, minor, 1, &mut startup) }.unwrap();
    unsafe { LIMITED.start(limited, minor, 2, &mut startup) }.unwrap();
    let runtime = unsafe {
        (&mut *(&raw mut MAJOR_RUNTIME)).write(RuntimeEntry::new(schedule_major, complete))
    };
    unsafe { execution.dispatchers.run(runtime) }.expect("major dispatcher")
}

fn execution() -> &'static Resident {
    unsafe { (&*(&raw const EXECUTION)).assume_init_ref() }
}

fn minor(processor: usize, index: usize) -> ! {
    assert!((1..3).contains(&index));
    assert_eq!(LOCALS[index].processor.load(Relaxed), processor);
    let line = Supervisor::take().expect("original minor reception").timer;
    assert_eq!(line.hart(), processor as u64);
    assert!(matches!(Supervisor::take(), Err(ReceptionError::Busy)));
    unsafe { (&mut *LOCALS[index].line.get()).write(line) };
    let (launch, runtime) = if index == 1 {
        (&MINOR, &MINOR_RUNTIME)
    } else {
        (&LIMITED, &LIMITED_RUNTIME)
    };
    let execution = execution();
    execution.check_launch(launch);
    unsafe { execution.dispatchers.run(runtime) }.expect("minor dispatcher")
}

fn schedule_major(complete: &'static fn() -> !) -> ! {
    schedule(0);
    await_flag(LOCALS[0].counter(), &LOCALS[1].done);
    await_flag(LOCALS[0].counter(), &SETTLEMENT_REJECTED);
    unit_material::finish();
    write(
        "PASS rv64-fund-smp funded-processors=2 overlapping=2 native-stops=3 capacity-replies=2 retired-funds=6 low-supply-rejections=2 terminal-stacks=3 renewed-units=2\n",
    );
    complete()
}

fn schedule_minor(_: &'static ()) -> ! {
    execution().check_peer_dispatcher(&MINOR, LOCALS[1].processor.load(Relaxed));
    schedule(1);
    loop {
        spin_loop();
    }
}

fn quota(index: usize) -> Duration {
    Duration::from_secs(4 + index as u64)
}

fn reject_attachment(_: &'static ()) -> ! {
    assert_eq!(limen_server::utils::sync::treaty::turn_capacity(), Some(2));
    let execution = execution();
    execution.check_peer_dispatcher(&LIMITED, LOCALS[2].processor.load(Relaxed));
    let prepared = prepare(2);
    let rejected = funded::attach_fund(&execution.room, &execution.dispatchers, prepared)
        .expect_err("two nodes cannot settle Direct with Cage");
    assert_eq!(
        rejected.reason,
        charge::FundError::Execution(FundReason::Acquire(
            limen_server::utils::sync::treaty::TurnAcquireError::Capacity
        ))
    );
    let (timer, periods) = rejected.prepared.return_supply();
    assert_eq!(
        core::ptr::from_mut(timer).addr(),
        LOCALS[2].timer.get().addr()
    );
    assert_eq!(periods.as_ptr(), LOCALS[2].periods.get().cast());
    assert!(matches!(timer.confirmed_deadline(), Ok(None)));
    assert_eq!(
        participation::attach(&execution.room, &execution.dispatchers),
        Err(ParticipationError::Acquire(
            limen_server::utils::sync::treaty::TurnAcquireError::Capacity
        ))
    );
    SETTLEMENT_REJECTED.store(1, Release);
    loop {
        spin_loop();
    }
}

fn prepare(index: usize) -> funded::PreparedFund<'static> {
    let local = &LOCALS[index];
    let hart = local.processor.load(Relaxed) as u64;
    let tree = unsafe { *(&*(&raw const DESCRIPTION)).assume_init_ref() };
    let cpus = RiscvCpus::read(&tree).unwrap().unwrap();
    let cpu = cpus.cpu(hart).unwrap();
    let isa = RiscvIsa::describe(&cpu).unwrap().unwrap();
    let timebase = RiscvTimebase::describe(&tree).unwrap().unwrap();
    let counter = unsafe { Counter::admit::<guest::CounterRegister>(timebase, hart) }.unwrap();
    let counter = unsafe { (&mut *local.counter.get()).write(counter) };
    let line = unsafe { (&mut *local.line.get()).assume_init_mut() };
    assert_eq!(line.hart(), hart);
    let mut timer =
        unsafe { Timer::admit_sstc::<guest::SstcRegisters>(&cpu, isa, counter, line) }.unwrap();
    let clock = counter.clock();
    let now = clock.sample().unwrap().count();
    let hertz = clock.frequency().get();
    loop {
        let result = if timer.pending_effect().unwrap() == Some(TimerEffect::Clearing) {
            timer.confirm_effect()
        } else {
            unsafe { timer.clear() }
        };
        match result {
            Err(Failure::Busy) if clock.sample().unwrap().count() < now + hertz => continue,
            result => result.unwrap(),
        }
        break;
    }
    let frequency = clock.frequency();
    let timing = unsafe {
        LocalTiming::admit(
            clock,
            TimingBounds {
                minimum_hertz: frequency,
                maximum_hertz: frequency,
                count_error: 1,
                valid: 0..=now + 12 * hertz,
            },
        )
    }
    .unwrap();
    local.closes.store((now + 8 * hertz) as usize, Relaxed);
    let config = funded::FundConfig {
        opens: clock.deadline(now),
        shuts: clock.deadline(now + 8 * hertz),
        quota: quota(index),
        ceiling: CEILING,
        stop: STOP,
    };
    let sign = unsafe { (&mut *local.sign.get()).write(Sign::new(clock)) };
    let periods = unsafe { &mut *local.periods.get() };
    let timer = unsafe { (&mut *local.timer.get()).write(StopSource::new(timer)) };
    let fund = unsafe { funded::PreparedFund::new(timer, timing, config, sign, periods) }.unwrap();
    unsafe { VECTORS[index].install() }.unwrap();
    fund
}

fn await_flag(counter: &Counter<'_>, flag: &AtomicUsize) {
    let clock = counter.clock();
    let limit = clock.sample().unwrap().count() + 12 * clock.frequency().get();
    while flag.load(Acquire) == 0 {
        assert!(
            clock.sample().unwrap().count() < limit,
            "peer did not publish"
        );
        spin_loop();
    }
}

fn schedule(index: usize) {
    let local = &LOCALS[index];
    let other = &LOCALS[1 - index];
    let execution = execution();
    let fund = funded::attach_fund(&execution.room, &execution.dispatchers, prepare(index))
        .expect("original funded participation");
    unsafe { (&mut *local.fund.get()).write(fund) };
    local.ready.store(1, Release);
    let fund = local.fund();
    let sign = local.sign();
    let counter = local.counter();
    await_flag(counter, &other.ready);
    assert_eq!(
        execution
            .room
            .funded_period(&execution.dispatchers, other.fund()),
        Err(limen_server::basis::room::Error::Gone),
    );
    assert_eq!(
        funded_deadlines::service_funded_deadlines(
            &execution.room,
            &execution.dispatchers,
            fund,
            other.sign(),
            NonZeroUsize::MIN
        ),
        Err(charge::FundError::Execution(FundReason::Timing)),
    );
    let period = execution
        .room
        .funded_period(&execution.dispatchers, fund)
        .unwrap();
    let span = (&raw const limen_test_shared_fund_begin).addr()
        ..(&raw const limen_test_shared_fund_end).addr();
    let unit = unsafe {
        limen_server::cross::founding::create_funded(
            &execution.units,
            &execution.room,
            fund,
            work,
            span.clone(),
        )
    }
    .unwrap();
    let admission = admission::submit(&execution.units, &execution.room, unit).unwrap();

    let first = charge_entry::enter_funded(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
        fund,
        sign,
    )
    .unwrap()
    .unwrap();
    assert_eq!(first.unit(), unit);
    assert_eq!(first.admission(), admission);
    assert_eq!(first.processor(), local.processor.load(Relaxed));
    assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(first)));
    assert_eq!(local.overlap.load(Acquire), 1);
    assert_eq!(local.spans.load(Relaxed), 1);
    assert_eq!(local.interrupts.load(Relaxed), 1);
    unsafe { (&mut *local.first.get()).write(first) };
    local.stopped.store(1, Release);
    await_flag(counter, &other.stopped);
    assert_eq!(
        charge_settlement::vacate_funded(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            fund,
            other.first()
        ),
        Err(charge::FundError::Execution(FundReason::Gone)),
    );
    assert_eq!(
        charge_settlement::vacate_funded(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            other.fund(),
            first
        ),
        Err(charge::FundError::Execution(FundReason::Gone)),
    );
    assert_eq!(
        funded::advance_funded_period(&execution.room, &execution.dispatchers, fund, period),
        Err(charge::FundError::Execution(FundReason::Busy)),
    );
    let initial = settle(execution, fund, first, counter);
    assert_eq!(initial.period, period);
    assert_eq!(initial.spent, initial.evidence.maximum);
    assert_eq!(initial.spent + initial.free, quota(index));
    assert_eq!(initial.excess, Duration::ZERO);
    assert!(initial.spent > Duration::ZERO);
    local.finish.store(1, Release);

    let next = charge_entry::enter_funded(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
        fund,
        sign,
    )
    .unwrap()
    .unwrap();
    assert_eq!(next.unit(), unit);
    assert_eq!(next.admission(), admission);
    assert_eq!(next.processor(), first.processor());
    assert_ne!(next, first);
    assert_eq!(local.spans.load(Relaxed), 1);
    assert_eq!(local.interrupts.load(Relaxed), 1);
    assert_eq!(
        charge_settlement::vacate_funded(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            fund,
            first
        ),
        Err(charge::FundError::Execution(FundReason::Gone)),
    );
    assert_eq!(
        charge_settlement::vacate_funded(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            fund,
            next
        ),
        Err(charge::FundError::Execution(FundReason::Unsupported))
    );
    assert_eq!(
        charge_settlement::vacate_funded_with_sign(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            fund,
            next,
            other.sign()
        ),
        Err(charge::FundError::Execution(FundReason::Timing))
    );
    let contender = unsafe {
        limen_server::cross::founding::create_funded(
            &execution.units,
            &execution.room,
            fund,
            full_wait,
            span,
        )
    }
    .unwrap();
    admission::submit(&execution.units, &execution.room, contender).unwrap();
    funded::begin_fund_detach(&execution.room, fund).unwrap();
    assert!(matches!(
        funded::detach_fund(&execution.room, &execution.dispatchers, fund, sign),
        Err(charge::FundError::Execution(FundReason::Busy))
    ));
    let closed = settle(execution, fund, next, counter);
    assert_eq!(closed.period, period);
    assert_eq!(closed.spent, initial.spent + closed.evidence.maximum);
    assert_eq!(closed.spent + closed.free, quota(index));
    assert_eq!(closed.excess, Duration::ZERO);
    let enter = || {
        charge_entry::enter_funded(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
            fund,
            sign,
        )
        .unwrap()
        .unwrap()
    };
    let contested = enter();
    assert_eq!(contested.unit(), contender);
    let denied = settle(execution, fund, contested, counter);
    assert_eq!(denied.period, period);
    assert_eq!(denied.spent, closed.spent + denied.evidence.maximum);
    // The accepted waiter owns the only Sign slot. Let its actual deadline
    // pass before the denied Unit receives its next Occupancy.
    loop {
        match funded_deadlines::service_funded_deadlines(
            &execution.room,
            &execution.dispatchers,
            fund,
            sign,
            NonZeroUsize::MIN,
        ) {
            Ok(DeadlineProgress::Idle) => break,
            Ok(DeadlineProgress::Recheck) => continue,
            Err(charge::FundError::Timer(error))
                if error.native::<Failure>() == Some(Failure::Busy) =>
            {
                continue;
            }
            Ok(DeadlineProgress::Armed | DeadlineProgress::AwaitInterrupt) => receive_idle(local),
            Err(error) => panic!("funded Sign: {error:?}"),
        }
    }
    let rejected = enter();
    assert_eq!(rejected.unit(), contender);
    let last = settle(execution, fund, rejected, counter);
    assert_eq!(last.period, period);
    assert_eq!(last.spent, denied.spent + last.evidence.maximum);
    ending::finish_end(&execution.units, &execution.room, contender).unwrap();
    assert_eq!(
        execution.units.reap(contender),
        Ok(End::Returned { value: RETURNED })
    );
    let returned = enter();
    assert_eq!(returned.unit(), unit);
    let final_charge = settle(execution, fund, returned, counter);
    assert_eq!(final_charge.period, period);
    assert_eq!(
        final_charge.spent,
        last.spent + final_charge.evidence.maximum
    );
    ending::finish_end(&execution.units, &execution.room, unit).unwrap();
    assert_eq!(
        execution.units.reap(unit),
        Ok(End::Returned { value: RETURNED })
    );
    assert_eq!(
        funded_deadlines::service_funded_deadlines(
            &execution.room,
            &execution.dispatchers,
            fund,
            sign,
            NonZeroUsize::MIN
        ),
        Ok(DeadlineProgress::Idle),
    );
    let clock = counter.clock();
    let closed_at_boundary = if index == 0 {
        // A drained participation may return unused future supply before the
        // original window expires. The other participant closes by elapsed time.
        assert!(clock.sample().unwrap().count() < local.closes.load(Relaxed) as u64);
        None
    } else {
        while clock.sample().unwrap().count() <= local.closes.load(Relaxed) as u64 {
            spin_loop();
        }
        Some(
            funded::advance_funded_period(&execution.room, &execution.dispatchers, fund, period)
                .unwrap(),
        )
    };
    let detached =
        funded::detach_fund(&execution.room, &execution.dispatchers, fund, sign).unwrap();
    let retained = detached.periods[0].settlement().unwrap();
    assert_eq!(retained.period, period);
    assert_eq!(retained.spent, final_charge.spent);
    if let Some(closed) = closed_at_boundary {
        assert_eq!(retained, closed);
    }
    assert!(detached.comparator.confirmed_deadline().unwrap().is_none());
    let (successor, shuts) = reattach(index, detached);
    assert_ne!(successor, fund);
    assert!(matches!(
        funded::begin_fund_detach(&execution.room, fund),
        Err(charge::FundError::Execution(FundReason::Gone))
    ));
    let (spent, original) = retire::check(index, fund, successor, shuts);
    let retired =
        funded::detach_fund(&execution.room, &execution.dispatchers, successor, sign).unwrap();
    assert_eq!(retired.periods[0].settlement().unwrap().spent, spent);
    let (renewed, _) = reattach(index, retired);
    assert_ne!(renewed, successor);
    retire::reuse(index, successor, renewed, original);
    participation::attach(&execution.room, &execution.dispatchers).unwrap();
    assert!(matches!(
        funded::detach_fund(&execution.room, &execution.dispatchers, fund, sign),
        Err(charge::FundError::Execution(FundReason::Gone))
    ));
    local.done.store(1, Release);
}

fn reattach(index: usize, detached: funded::DetachedFund) -> (FundId, u64) {
    let execution = execution();
    let local = &LOCALS[index];
    let clock = local.counter().clock();
    let sign = local.sign();
    // Reuse these exact supplies for an independent participation. Returning
    // the historical accounts gave their owner permission to clear them.
    detached.periods.fill_with(|| PeriodRecord::EMPTY);
    let now = clock.sample().unwrap().count();
    let frequency = clock.frequency();
    let timing = unsafe {
        LocalTiming::admit(
            clock,
            TimingBounds {
                minimum_hertz: frequency,
                maximum_hertz: frequency,
                count_error: 1,
                valid: now..=now + 12 * frequency.get(),
            },
        )
    }
    .unwrap();
    let config = funded::FundConfig {
        opens: clock.deadline(now),
        shuts: clock.deadline(now + 3 * frequency.get()),
        quota: if index == 0 { CEILING } else { CEILING * 2 },
        ceiling: CEILING,
        stop: STOP,
    };
    let prepared = unsafe {
        funded::PreparedFund::new(detached.comparator, timing, config, sign, detached.periods)
    }
    .unwrap();
    let fund = funded::attach_fund(&execution.room, &execution.dispatchers, prepared).unwrap();
    (fund, now + 3 * frequency.get())
}

fn settle(
    execution: &Resident,
    fund: FundId,
    occupancy: Occupancy,
    counter: &Counter<'_>,
) -> ChargeSettlement {
    let clock = counter.clock();
    let limit = clock.sample().unwrap().count() + clock.frequency().get();
    loop {
        match charge_settlement::vacate_funded_with_sign(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            fund,
            occupancy,
            local_for(counter.clock().processor()).sign(),
        ) {
            Err(charge::FundError::Timer(error))
                if error.native::<Failure>() == Some(Failure::Busy) =>
            {
                assert!(
                    clock.sample().unwrap().count() < limit,
                    "original timer did not drain"
                );
                spin_loop();
            }
            result => return result.unwrap(),
        }
    }
}

fn local_for(processor: usize) -> &'static Local {
    LOCALS
        .iter()
        .find(|local| local.processor.load(Relaxed) == processor)
        .unwrap()
}

fn receive_idle(local: &'static Local) {
    let clock = local.counter().clock();
    let before = local.interrupts.load(Relaxed);
    let until = clock.sample().unwrap().count() + 2 * clock.frequency().get();
    unsafe {
        asm!("csrsi sstatus, 2","2: ld t0, 0({counter})","bne t0, {before}, 3f","rdtime t1","bltu t1, {until}, 2b","3: csrci sstatus, 2",
            counter=in(reg) local.interrupts.as_ptr(),before=in(reg) before,until=in(reg) until,out("t0") _,out("t1") _,options(nostack));
    }
    assert_eq!(local.interrupts.load(Relaxed), before + 1);
}

fn full_wait(current: &mut Current) -> u64 {
    let local = local_for(current.processor());
    let clock = local.counter().clock();
    let target = clock.sample().unwrap().count() + clock.frequency().get() / 6;
    assert_eq!(
        unsafe { current.wait_until(local.sign(), clock.deadline(target)) },
        Err(Error::Capacity)
    );
    assert!(clock.sample().unwrap().count() >= target);
    RETURNED
}

fn interrupt(index: &usize, capture: Interrupt<'_>) {
    let local = &LOCALS[*index];
    assert_eq!(capture.processor().get(), local.processor.load(Relaxed));
    let execution = execution();
    if execution
        .dispatchers
        .funded_interrupt(execution.terminal, capture)
        .unwrap()
    {
        local.interrupts.fetch_add(1, Relaxed);
    }
}

fn work(current: &mut Current) -> u64 {
    let index = LOCALS
        .iter()
        .position(|local| local.processor.load(Relaxed) == current.processor())
        .unwrap();
    let local = &LOCALS[index];
    let other = &LOCALS[1 - index];
    let clock = local.counter().clock();
    let now = clock.sample().unwrap().count();
    let hertz = clock.frequency().get();
    let wrong = Sign::<1, _>::new(clock);
    assert_eq!(
        unsafe { current.wait_until(&wrong, clock.deadline(now + hertz)) },
        Err(Error::Timing)
    );
    let value = unsafe {
        native_work(
            other.entered.as_ptr(),
            local.entered.as_ptr(),
            local.finish.as_ptr(),
            now + 4 * hertz,
            local.overlap.as_ptr(),
            local.spans.as_ptr(),
        )
    };
    assert_eq!(value, RETURNED, "original native continuation");
    let wait_at = clock.sample().unwrap().count() + clock.frequency().get() * 3 / 4;
    unsafe { current.wait_until(local.sign(), clock.deadline(wait_at)) }.unwrap();
    assert!(clock.sample().unwrap().count() >= wait_at);
    value
}

#[unsafe(naked)]
unsafe extern "C" fn native_work(
    other: *const usize,
    entered: *mut usize,
    finish: *const usize,
    watchdog: u64,
    overlap: *mut usize,
    spans: *mut usize,
) -> u64 {
    naked_asm!(
        ".global limen_test_shared_fund_begin",
        "limen_test_shared_fund_begin:",
        "addi sp, sp, -16",
        "li t2, 0x13579bdf",
        "sd t2, 8(sp)",
        "li a6, 0x2468ace0",
        "li t0, 1",
        "amoadd.d zero, t0, (a5)",
        "amoswap.d.rl zero, t0, (a1)",
        "csrsi sstatus, 2",
        "2: ld t0, 0(a0)",
        "fence r, rw",
        "beqz t0, 3f",
        "li t0, 1",
        "amoswap.d.rl zero, t0, (a4)",
        "3: ld t0, 0(a2)",
        "fence r, rw",
        "bnez t0, 4f",
        "rdtime t0",
        "bltu t0, a3, 2b",
        "li a0, 0",
        "j 5f",
        "4: li a0, 1",
        "ld t0, 8(sp)",
        "li t1, 0x13579bdf",
        "bne t0, t1, 5f",
        "bne t2, t1, 5f",
        "li t1, 0x2468ace0",
        "bne a6, t1, 5f",
        "li a0, {returned}",
        "5: csrci sstatus, 2",
        "addi sp, sp, 16",
        ".global limen_test_shared_fund_end",
        "limen_test_shared_fund_end:",
        "ret",
        returned = const RETURNED,
    );
}
