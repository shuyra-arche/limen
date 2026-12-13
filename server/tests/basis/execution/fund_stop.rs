//! The original Sstc budget interrupt, stopped occupancy and saved continuation.

use core::{
    arch::{asm, naked_asm},
    hint::spin_loop,
    mem::MaybeUninit,
    num::NonZeroUsize,
    sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    time::Duration,
};
use guest::execution::Resident;
use limen_server::basis::room::{ChargeSettlement, PeriodKey, PeriodRecord};
use limen_server::cross::admission;
use limen_server::cross::continuation::Current;
use limen_server::cross::continuation::ending;
use limen_server::cross::continuation::ending::Error as EndingError;
use limen_server::cross::occupancy::Error as OccupancyError;
use limen_server::cross::occupancy::charge;
use limen_server::cross::occupancy::charge::Reason as FundReason;
use limen_server::cross::occupancy::charge::entry as charge_entry;
use limen_server::cross::occupancy::charge::settlement as charge_settlement;
use limen_server::cross::occupancy::leave as occupancy_leave;
use limen_server::cross::park::DeadlineProgress;
use limen_server::cross::park::deadline as funded_deadlines;
use limen_server::cross::participation::funded;
use metal_riscv64::processor::execution::component::{Component, Floating, Image, Pause, Segment};

use {
    limen_server::{
        basis::{
            room::{FundId, Occupancy},
            sign::Sign,
            unit::{End, Lifecycle},
        },
        entry::{boot::Boot, hook::Binding},
    },
    metal::{
        boot::treaty::write,
        chrono::treaty::{LocalTiming, StopBounds, TimingBounds},
        interrupt::treaty::StopSource,
        processor::treaty::{InstallError, Interrupt, RuntimeTrap, Sources, extension::Supply},
    },
    metal_riscv64::interrupt::timer::{Failure, Timer},
};

#[path = "riscv_timer.rs"]
mod setup;

const QUOTA: Duration = Duration::from_secs(2);
const CEILING: Duration = Duration::from_millis(350);
const STOP: StopBounds = StopBounds {
    elapsed: Duration::from_millis(200),
    charged: Duration::from_millis(200),
    start: Duration::from_millis(25),
};
const RETURNED: u64 = 33;

static mut TIMER: MaybeUninit<StopSource<Timer<'static>>> = MaybeUninit::uninit();
static mut PERIODS: [PeriodRecord; 2] = [const { PeriodRecord::EMPTY }; 2];
static mut SIGN: MaybeUninit<Sign<'static, 2, Occupancy>> = MaybeUninit::uninit();
static WAIT_AT: AtomicU64 = AtomicU64::new(0);
static WAIT_SPANS: AtomicUsize = AtomicUsize::new(0);
static SHARED_SPANS: AtomicUsize = AtomicUsize::new(0);
static SHARED_COMPARISON: AtomicU64 = AtomicU64::new(0);
static SHARED_FINISH: AtomicBool = AtomicBool::new(false);
static FIRST_ENTRY: AtomicU64 = AtomicU64::new(0);
static FIRST_COMPARISON: AtomicU64 = AtomicU64::new(0);
static ENTRIES: AtomicUsize = AtomicUsize::new(0);
static SPAN_ENTRIES: AtomicUsize = AtomicUsize::new(0);
static INTERRUPTS: AtomicUsize = AtomicUsize::new(0);
static MAY_FINISH: AtomicBool = AtomicBool::new(false);
static EXTENSION_FINISH: AtomicBool = AtomicBool::new(false);
static EXTENSION_ENTRIES: AtomicUsize = AtomicUsize::new(0);
static mut EXTENSION_MATERIAL: [u64; 33] = [0; 33];
static mut EXTENSION_SEGMENT: MaybeUninit<Segment<'static>> = MaybeUninit::uninit();
static mut EXTENSION_SUPPLY: MaybeUninit<Supply> = MaybeUninit::uninit();
static mut HANDLER_MATERIAL: [u64; 33] = [0; 33];
static mut HANDLER_SEGMENT: MaybeUninit<Segment<'static>> = MaybeUninit::uninit();

static HOOK: Binding<()> = Binding::new((), timer_interrupt);
static VECTORS: RuntimeTrap = RuntimeTrap::new(HOOK.entry(), Sources::Timer);

unsafe extern "C" {
    static limen_test_budget_begin: u8;
    static limen_test_budget_end: u8;
    static limen_test_funded_extension_begin: u8;
    static limen_test_funded_extension_end: u8;
    static limen_test_funded_extension_first_use: u8;
}

pub(crate) fn check(boot: Boot<'_>, complete: fn() -> !) -> ! {
    let (shape, component) = unsafe { Component::floating(boot.riscv_cpus()) }.unwrap();
    assert_eq!(shape, Floating::Double);
    let supply = unsafe {
        let image = Image::new(component, &mut *(&raw mut EXTENSION_MATERIAL))
            .unwrap()
            .with_first_use((&raw const limen_test_funded_extension_first_use).addr())
            .unwrap();
        let span = (&raw const limen_test_funded_extension_begin).addr()
            ..(&raw const limen_test_funded_extension_end).addr();
        let segment = Segment::new(image, None, extension_work, 0)
            .unwrap()
            .with_recovery(span)
            .unwrap();
        (&mut *(&raw mut EXTENSION_SEGMENT)).write(segment).supply()
    };
    unsafe { (&mut *(&raw mut EXTENSION_SUPPLY)).write(supply) };
    let (_, component) = unsafe { Component::floating(boot.riscv_cpus()) }.unwrap();
    unsafe {
        let image = Image::new(component, &mut *(&raw mut HANDLER_MATERIAL)).unwrap();
        let segment = Segment::new(image, None, handler_work, 0).unwrap();
        (&mut *(&raw mut HANDLER_SEGMENT)).write(segment);
    }
    setup::run(boot, None, None, dispatch, complete)
}

fn dispatch(
    setup::Prepared {
        timer,
        direct,
        complete,
    }: setup::Prepared,
) -> ! {
    assert!(direct);
    let clock = setup::counter().clock();
    let start = clock.sample().unwrap().count();
    let hertz = clock.frequency();
    let shuts = start + 2 * hertz.get();
    // This fixture supplies a timing profile for the original QEMU virtual
    // counter. The native test covers the actual IRQ and accounting sequence.
    let timing = unsafe {
        LocalTiming::admit(
            clock,
            TimingBounds {
                minimum_hertz: hertz,
                maximum_hertz: hertz,
                count_error: 1,
                valid: 0..=start + 8 * hertz.get(),
            },
        )
    }
    .expect("local virtual time profile");
    let configuration = funded::FundConfig {
        opens: clock.deadline(start),
        shuts: clock.deadline(shuts),
        quota: QUOTA,
        ceiling: CEILING,
        stop: STOP,
    };
    // The original timer line and counter are resident. The test admits only
    // the bounded native code span on this isolated Hart under this profile.
    let sign: &'static Sign<'static, 2, Occupancy> =
        unsafe { (&mut *(&raw mut SIGN)).write(Sign::new(clock)) };
    let records = unsafe { &mut *(&raw mut PERIODS) };
    let timer = unsafe { (&mut *(&raw mut TIMER)).write(StopSource::new(timer)) };
    let owner = unsafe { funded::PreparedFund::new(timer, timing, configuration, sign, records) }
        .expect("original Fund");
    let execution = setup::execution();
    let Err(rejected) = funded::attach_fund(&execution.room, &execution.dispatchers, owner) else {
        panic!("unqualified comparator was attached");
    };
    assert_eq!(
        rejected.reason,
        charge::FundError::Execution(FundReason::Protection)
    );
    unsafe { VECTORS.install() }.expect("permanent native timer entry");
    assert_eq!(unsafe { VECTORS.install() }, Err(InstallError::Occupied));
    let owner = funded::attach_fund(&execution.room, &execution.dispatchers, rejected.prepared)
        .expect("attach original Fund");
    let first_period = execution
        .room
        .funded_period(&execution.dispatchers, owner)
        .unwrap();
    assert_eq!(first_period.window().get(), 1);
    assert_eq!(
        funded::advance_funded_period(&execution.room, &execution.dispatchers, owner, first_period),
        Err(charge::FundError::Execution(FundReason::Timing)),
    );
    let span =
        (&raw const limen_test_budget_begin).addr()..(&raw const limen_test_budget_end).addr();
    let unit = unsafe {
        limen_server::cross::founding::create_funded(
            &execution.units,
            &execution.room,
            owner,
            work,
            span.clone(),
        )
    }
    .expect("funded native work");
    let admission =
        admission::submit(&execution.units, &execution.room, unit).expect("one original admission");

    let first = charge_entry::enter_funded(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
        owner,
        sign,
    )
    .unwrap()
    .expect("stopped occupancy");
    assert_eq!(first.unit(), unit);
    assert_eq!(first.admission(), admission);
    assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(first)));
    assert_eq!(execution.units.lifecycle(unit), Ok(Lifecycle::Living));
    assert_eq!(
        ending::finish_end(&execution.units, &execution.room, unit),
        Err(EndingError::Busy)
    );
    assert!(
        charge_entry::enter_funded(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
            owner,
            sign
        )
        .is_err()
    );
    assert_eq!(
        occupancy_leave::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            first
        ),
        Err(OccupancyError::Unsupported)
    );
    assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(first)));
    assert_eq!(ENTRIES.load(Ordering::Relaxed), 1);
    assert_eq!(SPAN_ENTRIES.load(Ordering::Relaxed), 1);
    assert_eq!(INTERRUPTS.load(Ordering::Relaxed), 1);
    let origin = FIRST_ENTRY.load(Ordering::Relaxed);
    let target = FIRST_COMPARISON.load(Ordering::Relaxed);
    assert!(origin < target && target <= clock.sample().unwrap().count());
    assert!(target - origin < CEILING.as_millis() as u64 * hertz.get() / 1000);

    assert_eq!(
        funded::advance_funded_period(&execution.room, &execution.dispatchers, owner, first_period),
        Err(charge::FundError::Execution(FundReason::Busy)),
    );
    let first_charge = settle(execution, owner, first);
    assert_eq!(first_charge.period, first_period);
    assert_eq!(first_charge.occupancy, first);
    assert_eq!(first_charge.spent, first_charge.evidence.maximum);
    check_charge(&first_charge);
    assert_eq!(execution.dispatchers.pending_leave(), Ok(None));
    assert!(matches!(
        charge_settlement::vacate_funded(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            owner,
            first
        ),
        Err(charge::FundError::Execution(FundReason::Gone))
    ));

    MAY_FINISH.store(true, Ordering::Release);
    let second = charge_entry::enter_funded(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
        owner,
        sign,
    )
    .unwrap()
    .expect("resumed occupancy");
    assert_ne!(second, first);
    assert_eq!(second.unit(), unit);
    assert_eq!(second.admission(), admission);
    assert_eq!(second.processor(), first.processor());
    assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(second)));
    assert_eq!(execution.units.lifecycle(unit), Ok(Lifecycle::Living));
    assert_eq!(ENTRIES.load(Ordering::Relaxed), 1);
    assert_eq!(SPAN_ENTRIES.load(Ordering::Relaxed), 1);
    assert_eq!(INTERRUPTS.load(Ordering::Relaxed), 1);
    assert!(matches!(
        charge_settlement::vacate_funded(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            owner,
            first
        ),
        Err(charge::FundError::Execution(FundReason::Gone))
    ));
    assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(second)));
    let second_charge = settle(execution, owner, second);
    assert_eq!(second_charge.period, first_period);
    assert_eq!(second_charge.occupancy, second);
    assert_eq!(
        second_charge.spent,
        first_charge.spent + second_charge.evidence.maximum
    );
    assert!(second_charge.free < first_charge.free);
    check_charge(&second_charge);

    assert_eq!(execution.dispatchers.pending_leave(), Ok(None));
    assert_eq!(service(execution, owner, sign), DeadlineProgress::Idle);
    assert!(
        charge_entry::enter_funded(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
            owner,
            sign
        )
        .unwrap()
        .is_none()
    );
    ending::finish_end(&execution.units, &execution.room, unit)
        .expect("returned continuation retired");
    assert_eq!(
        execution.units.reap(unit),
        Ok(End::Returned { value: RETURNED })
    );

    shared_deadline(execution, owner, sign, span.clone(), second_charge);
    extension_budget(execution, owner, sign, first_period);
    cross_period(execution, owner, sign, span.clone(), first_period, shuts);

    let blocked = unsafe {
        limen_server::cross::founding::create_funded(
            &execution.units,
            &execution.room,
            owner,
            work,
            span,
        )
    }
    .unwrap();
    admission::submit(&execution.units, &execution.room, blocked).unwrap();
    let near_shut = shuts + 2 * hertz.get() - hertz.get() / 10;
    while clock.sample().unwrap().count() < near_shut {
        spin_loop();
    }
    // This Period has remaining quota, but less elapsed time than the
    // admitted stop tail. There is no comparison that can cover a Start.
    assert!(matches!(
        charge_entry::enter_funded(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
            owner,
            sign
        ),
        Err(charge::FundError::Execution(FundReason::Timing))
    ));
    assert_eq!(execution.dispatchers.pending_leave(), Ok(None));
    assert_eq!(execution.units.lifecycle(blocked), Ok(Lifecycle::Living));
    assert_eq!(ENTRIES.load(Ordering::Relaxed), 1);
    assert_eq!(comparison(), u64::MAX);
    let last = execution
        .room
        .funded_period(&execution.dispatchers, owner)
        .unwrap();
    while clock.sample().unwrap().count() < shuts + 2 * hertz.get() + hertz.get() / 100 {
        spin_loop();
    }
    let closed =
        funded::advance_funded_period(&execution.room, &execution.dispatchers, owner, last)
            .unwrap();
    assert_eq!(closed.period, last);
    assert_eq!(closed.spent + closed.free, closed.quota);
    assert_eq!(
        execution
            .room
            .closed_funded_period(&execution.dispatchers, owner, last),
        Ok(closed)
    );
    assert_eq!(
        execution.room.funded_period(&execution.dispatchers, owner),
        Err(limen_server::basis::room::Error::Gone),
    );
    assert_eq!(
        charge_entry::enter_funded(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
            owner,
            sign
        ),
        Err(charge::FundError::Execution(FundReason::Gone)),
    );

    write(
        "PASS rv64-fund budget-stop=1 shared-stop=1 sign-resume=1 idle-sign=1 cross-period=1 late-settlement=1 denied-start=1 exhausted=1\n",
    );
    complete()
}

fn extension_budget(
    execution: &'static Resident,
    owner: FundId,
    sign: &'static Sign<'static, 2, Occupancy>,
    period: PeriodKey,
) {
    let supply = unsafe { (&*(&raw const EXTENSION_SUPPLY)).assume_init_ref() };
    let unit = unsafe {
        limen_server::cross::founding::create_funded_segment(
            &execution.units,
            &execution.room,
            owner,
            run_extension,
            supply,
        )
    }
    .unwrap();
    let admission = admission::submit(&execution.units, &execution.room, unit).unwrap();
    let interrupts = INTERRUPTS.load(Ordering::Relaxed);
    let stopped = charge_entry::enter_funded(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
        owner,
        sign,
    )
    .unwrap()
    .unwrap();
    assert_eq!(stopped.unit(), unit);
    assert_eq!(stopped.admission(), admission);
    assert_eq!(execution.units.lifecycle(unit), Ok(Lifecycle::Living));
    assert_eq!(INTERRUPTS.load(Ordering::Relaxed), interrupts + 1);
    let first = settle(execution, owner, stopped);
    assert_eq!(first.period, period);
    check_charge(&first);

    EXTENSION_FINISH.store(true, Ordering::Release);
    let returned = charge_entry::enter_funded(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
        owner,
        sign,
    )
    .unwrap()
    .unwrap();
    assert_eq!(returned.unit(), unit);
    assert_eq!(returned.admission(), admission);
    assert_eq!(returned.processor(), stopped.processor());
    assert_ne!(returned, stopped);
    assert_eq!(EXTENSION_ENTRIES.load(Ordering::Relaxed), 1);
    let second = settle(execution, owner, returned);
    assert_eq!(second.period, period);
    assert_eq!(second.spent, first.spent + second.evidence.maximum);
    check_charge(&second);
    ending::finish_end(&execution.units, &execution.room, unit).unwrap();
    assert_eq!(
        execution.units.reap(unit),
        Ok(End::Returned { value: RETURNED })
    );
    assert_eq!(service(execution, owner, sign), DeadlineProgress::Idle);
    write("PASS rv64-fund-extension first-use=1 budget-stop=1 restore=1 separate-charges=1\n");
}

fn run_extension(current: &mut Current) -> u64 {
    assert_eq!(EXTENSION_ENTRIES.fetch_add(1, Ordering::Relaxed), 0);
    unsafe { current.run_segment() }.unwrap() as u64
}

#[unsafe(naked)]
unsafe extern "C" fn extension_work(_window: *mut (), _pause: Pause, _argument: usize) -> usize {
    naked_asm!(
        ".global limen_test_funded_extension_first_use",
        "limen_test_funded_extension_first_use:",
        "csrr t0, fcsr",
        "bnez t0, 4f",
        "li t0, {value}",
        "fmv.d.x f20, t0",
        ".global limen_test_funded_extension_begin",
        "limen_test_funded_extension_begin:",
        "csrsi sstatus, 2",
        "2: la t0, {finish}",
        "lbu t0, 0(t0)",
        "beqz t0, 2b",
        "csrci sstatus, 2",
        ".global limen_test_funded_extension_end",
        "limen_test_funded_extension_end:",
        "fmv.x.d a0, f20",
        "ret",
        "4: li a0, 0",
        "ret",
        value = const RETURNED,
        finish = sym EXTENSION_FINISH,
    );
}

fn cross_period(
    execution: &'static Resident,
    owner: FundId,
    sign: &'static Sign<'static, 2, Occupancy>,
    span: core::ops::Range<usize>,
    first: PeriodKey,
    shuts: u64,
) {
    let clock = setup::counter().clock();
    let hertz = clock.frequency().get();
    let deadline = shuts + hertz / 2;
    WAIT_AT.store(deadline, Ordering::Relaxed);
    let waiter = unsafe {
        limen_server::cross::founding::create_funded(
            &execution.units,
            &execution.room,
            owner,
            wait_for_sign,
            span,
        )
    }
    .unwrap();
    let admission = admission::submit(&execution.units, &execution.room, waiter).unwrap();
    let parked = charge_entry::enter_funded(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
        owner,
        sign,
    )
    .unwrap()
    .unwrap();
    assert_eq!(parked.unit(), waiter);
    assert_eq!(parked.admission(), admission);
    assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(parked)));
    assert!(clock.sample().unwrap().count() < shuts);

    // Actual departure and Meter close have occurred, but the original
    // Room charge/leave deliberately remain unsettled across the boundary.
    while clock.sample().unwrap().count() < shuts + hertz / 100 {
        spin_loop();
    }
    assert_eq!(
        funded::advance_funded_period(&execution.room, &execution.dispatchers, owner, first),
        Err(charge::FundError::Execution(FundReason::Busy)),
    );
    let old_charge = settle(execution, owner, parked);
    check_charge(&old_charge);
    assert_eq!(old_charge.period, first);
    let old = funded::advance_funded_period(&execution.room, &execution.dispatchers, owner, first)
        .unwrap();
    assert_eq!(old.period, first);
    assert_eq!(old.quota, QUOTA);
    assert_eq!(old.spent, old_charge.spent);
    assert_eq!(old.free, old_charge.free);
    assert_eq!(old.excess, Duration::ZERO);
    let next = execution
        .room
        .funded_period(&execution.dispatchers, owner)
        .unwrap();
    assert_eq!(next.window().get(), 2);
    assert_ne!(next, first);
    assert_eq!(
        funded::advance_funded_period(&execution.room, &execution.dispatchers, owner, first),
        Err(charge::FundError::Execution(FundReason::Gone)),
    );
    assert_eq!(
        execution
            .room
            .closed_funded_period(&execution.dispatchers, owner, first),
        Ok(old)
    );

    // The original old budget comparison may still need actual reception.
    // Advance itself cannot erase the original timer or Sign obligation.
    let progress = service(execution, owner, sign);
    if progress == DeadlineProgress::AwaitInterrupt {
        receive_idle(deadline);
        assert_eq!(service(execution, owner, sign), DeadlineProgress::Armed);
    } else {
        assert_eq!(progress, DeadlineProgress::Armed);
    }
    assert_eq!(comparison(), deadline);
    assert!(clock.sample().unwrap().count() < deadline);
    assert!(
        charge_entry::enter_funded(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
            owner,
            sign
        )
        .unwrap()
        .is_none()
    );

    receive_idle(deadline + hertz);
    assert_eq!(service(execution, owner, sign), DeadlineProgress::Idle);
    let resumed = charge_entry::enter_funded(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
        owner,
        sign,
    )
    .unwrap()
    .unwrap();
    assert_eq!(resumed.unit(), waiter);
    assert_eq!(resumed.admission(), admission);
    assert_ne!(resumed, parked);
    assert_eq!(
        charge_settlement::vacate_funded(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            owner,
            parked
        ),
        Err(charge::FundError::Execution(FundReason::Gone)),
    );
    let new_charge = settle(execution, owner, resumed);
    check_charge(&new_charge);
    assert_eq!(new_charge.period, next);
    assert_eq!(new_charge.spent, new_charge.evidence.maximum);
    assert_eq!(
        execution
            .room
            .closed_funded_period(&execution.dispatchers, owner, first),
        Ok(old)
    );
    ending::finish_end(&execution.units, &execution.room, waiter).unwrap();
    assert_eq!(
        execution.units.reap(waiter),
        Ok(End::Returned { value: RETURNED })
    );
    assert_eq!(service(execution, owner, sign), DeadlineProgress::Idle);
}

fn service(execution: &Resident, owner: FundId, sign: &Sign<'_, 2, Occupancy>) -> DeadlineProgress {
    let clock = setup::counter().clock();
    let limit = clock.sample().unwrap().count() + clock.frequency().get();
    loop {
        match funded_deadlines::service_funded_deadlines(
            &execution.room,
            &execution.dispatchers,
            owner,
            sign,
            NonZeroUsize::MIN,
        ) {
            Ok(DeadlineProgress::Recheck) => {}
            Err(charge::FundError::Timer(error))
                if error.native::<Failure>() == Some(Failure::Busy) => {}
            progress => return progress.expect("original Sign service"),
        }
        assert!(
            clock.sample().unwrap().count() < limit,
            "original comparison did not settle"
        );
        spin_loop();
    }
}

fn shared_deadline(
    execution: &'static Resident,
    owner: FundId,
    sign: &'static Sign<'static, 2, Occupancy>,
    span: core::ops::Range<usize>,
    previous: ChargeSettlement,
) {
    let clock = setup::counter().clock();
    let hertz = clock.frequency().get();
    let wrong = Sign::<1, _>::new(clock);
    assert_eq!(
        funded_deadlines::service_funded_deadlines(
            &execution.room,
            &execution.dispatchers,
            owner,
            &wrong,
            NonZeroUsize::MIN
        ),
        Err(charge::FundError::Execution(FundReason::Timing)),
    );

    let waiter = unsafe {
        limen_server::cross::founding::create_funded(
            &execution.units,
            &execution.room,
            owner,
            wait_for_sign,
            span.clone(),
        )
    }
    .unwrap();
    let runner = unsafe {
        limen_server::cross::founding::create_funded(
            &execution.units,
            &execution.room,
            owner,
            shared_work,
            span.clone(),
        )
    }
    .unwrap();
    let deadline = clock.sample().unwrap().count() + hertz / 10;
    WAIT_AT.store(deadline, Ordering::Relaxed);
    let wait_admission = admission::submit(&execution.units, &execution.room, waiter).unwrap();
    let parked = charge_entry::enter_funded(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
        owner,
        sign,
    )
    .unwrap()
    .unwrap();
    assert_eq!(parked.unit(), waiter);
    assert_eq!(parked.admission(), wait_admission);
    assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(parked)));
    assert_eq!(
        occupancy_leave::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            parked
        ),
        Err(OccupancyError::Unsupported)
    );
    let wait_charge = settle(execution, owner, parked);
    check_charge(&wait_charge);
    assert_eq!(
        wait_charge.spent,
        previous.spent + wait_charge.evidence.maximum,
    );
    assert_eq!(WAIT_SPANS.load(Ordering::Relaxed), 1);

    assert_eq!(service(execution, owner, sign), DeadlineProgress::Armed);
    assert_eq!(comparison(), deadline);
    assert!(clock.sample().unwrap().count() < deadline);
    assert!(
        charge_entry::enter_funded(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
            owner,
            sign
        )
        .unwrap()
        .is_none()
    );

    let runner_admission = admission::submit(&execution.units, &execution.room, runner).unwrap();
    let interrupts = INTERRUPTS.load(Ordering::Relaxed);
    let stopped = charge_entry::enter_funded(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
        owner,
        sign,
    )
    .unwrap()
    .unwrap();
    assert_eq!(stopped.unit(), runner);
    assert_eq!(stopped.admission(), runner_admission);
    assert_eq!(SHARED_COMPARISON.load(Ordering::Relaxed), deadline);
    assert_eq!(comparison(), deadline);
    assert!(clock.sample().unwrap().count() >= deadline);
    assert_eq!(INTERRUPTS.load(Ordering::Relaxed), interrupts + 1);
    assert_eq!(WAIT_SPANS.load(Ordering::Relaxed), 1);
    let stopped_charge = settle(execution, owner, stopped);
    check_charge(&stopped_charge);
    assert_eq!(
        stopped_charge.spent,
        wait_charge.spent + stopped_charge.evidence.maximum,
    );
    assert_eq!(service(execution, owner, sign), DeadlineProgress::Idle);

    // The real comparison was accepted and the original charged Unit
    // left its stack before the Sign waiter could become Ready.
    SHARED_FINISH.store(true, Ordering::Release);
    let returned = charge_entry::enter_funded(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
        owner,
        sign,
    )
    .unwrap()
    .unwrap();
    assert_eq!(returned.unit(), runner);
    assert_eq!(returned.admission(), runner_admission);
    assert_ne!(returned, stopped);
    assert_eq!(SHARED_SPANS.load(Ordering::Relaxed), 1);
    assert_eq!(
        charge_settlement::vacate_funded(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            owner,
            stopped
        ),
        Err(charge::FundError::Execution(FundReason::Gone)),
    );
    let returned_charge = settle(execution, owner, returned);
    check_charge(&returned_charge);
    ending::finish_end(&execution.units, &execution.room, runner).unwrap();
    assert_eq!(
        execution.units.reap(runner),
        Ok(End::Returned { value: RETURNED })
    );

    let resumed = charge_entry::enter_funded(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
        owner,
        sign,
    )
    .unwrap()
    .unwrap();
    assert_eq!(resumed.unit(), waiter);
    assert_eq!(resumed.admission(), wait_admission);
    assert_ne!(resumed, parked);
    assert_eq!(WAIT_SPANS.load(Ordering::Relaxed), 2);
    let resumed_charge = settle(execution, owner, resumed);
    check_charge(&resumed_charge);
    assert_eq!(
        resumed_charge.spent,
        returned_charge.spent + resumed_charge.evidence.maximum,
    );
    ending::finish_end(&execution.units, &execution.room, waiter).unwrap();
    assert_eq!(
        execution.units.reap(waiter),
        Ok(End::Returned { value: RETURNED })
    );
    assert_eq!(service(execution, owner, sign), DeadlineProgress::Idle);

    // The same owner must also accept a native Sign IRQ while no Charge
    // is active, not require a fictitious running Unit.
    let idle_waiter = unsafe {
        limen_server::cross::founding::create_funded(
            &execution.units,
            &execution.room,
            owner,
            wait_for_sign,
            span,
        )
    }
    .unwrap();
    let idle_deadline = clock.sample().unwrap().count() + hertz / 10;
    WAIT_AT.store(idle_deadline, Ordering::Relaxed);
    let idle_admission = admission::submit(&execution.units, &execution.room, idle_waiter).unwrap();
    let idle_parked = charge_entry::enter_funded(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
        owner,
        sign,
    )
    .unwrap()
    .unwrap();
    assert_eq!(idle_parked.unit(), idle_waiter);
    check_charge(&settle(execution, owner, idle_parked));
    assert_eq!(service(execution, owner, sign), DeadlineProgress::Armed);
    assert_eq!(comparison(), idle_deadline);
    receive_idle(idle_deadline + hertz);
    assert_eq!(service(execution, owner, sign), DeadlineProgress::Idle);
    let idle_resumed = charge_entry::enter_funded(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
        owner,
        sign,
    )
    .unwrap()
    .unwrap();
    assert_eq!(idle_resumed.unit(), idle_waiter);
    assert_eq!(idle_resumed.admission(), idle_admission);
    assert_ne!(idle_resumed, idle_parked);
    check_charge(&settle(execution, owner, idle_resumed));
    ending::finish_end(&execution.units, &execution.room, idle_waiter).unwrap();
    assert_eq!(
        execution.units.reap(idle_waiter),
        Ok(End::Returned { value: RETURNED })
    );
    assert_eq!(service(execution, owner, sign), DeadlineProgress::Idle);
}

fn receive_idle(until: u64) {
    let previous = INTERRUPTS.load(Ordering::Relaxed);
    unsafe {
        asm!(
            "csrsi sstatus, 2",
            "2: ld t0, 0({interrupts})",
            "bne t0, {previous}, 3f",
            "rdtime t1",
            "bltu t1, {until}, 2b",
            "3: csrci sstatus, 2",
            interrupts = in(reg) INTERRUPTS.as_ptr(),
            previous = in(reg) previous,
            until = in(reg) until,
            out("t0") _,
            out("t1") _,
            options(nostack),
        );
    }
    assert_eq!(INTERRUPTS.load(Ordering::Relaxed), previous + 1);
}

fn wait_for_sign(current: &mut Current) -> u64 {
    let clock = setup::counter().clock();
    let hertz = clock.frequency().get();
    let deadline = WAIT_AT.load(Ordering::Relaxed);
    let now = clock.sample().unwrap().count();
    assert!(now < deadline);
    let original = unsafe {
        budget_work(
            MAY_FINISH.as_ptr(),
            now + hertz,
            hertz / 500,
            WAIT_SPANS.as_ptr(),
        )
    };
    assert_eq!(original, RETURNED);
    let sign = unsafe { (&*(&raw const SIGN)).assume_init_ref() };
    // The real QEMU fixture has one processor and no competing Turn
    // access. Its masked Arm and departure are included in STOP.
    // A reached deadline completes in this original Occupancy, without
    // publishing a Tock or consuming another Charge.
    unsafe { current.wait_until(sign, clock.deadline(now)) }.unwrap();
    unsafe { current.wait_until(sign, clock.deadline(deadline)) }.unwrap();
    let now = clock.sample().unwrap().count();
    assert!(now >= deadline);
    unsafe {
        budget_work(
            MAY_FINISH.as_ptr(),
            now + hertz,
            hertz / 500,
            WAIT_SPANS.as_ptr(),
        )
    }
}

fn shared_work(_: &mut Current) -> u64 {
    let clock = setup::counter().clock();
    let now = clock.sample().unwrap().count();
    let hertz = clock.frequency().get();
    SHARED_COMPARISON.store(comparison(), Ordering::Relaxed);
    unsafe {
        budget_work(
            SHARED_FINISH.as_ptr(),
            now + hertz,
            hertz / 500,
            SHARED_SPANS.as_ptr(),
        )
    }
}

fn settle(execution: &Resident, owner: FundId, occupancy: Occupancy) -> ChargeSettlement {
    assert_eq!(
        occupancy_leave::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            occupancy
        ),
        Err(OccupancyError::Unsupported)
    );
    assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(occupancy)));
    let clock = setup::counter().clock();
    let limit = clock.sample().unwrap().count() + clock.frequency().get() / 10;
    loop {
        match charge_settlement::vacate_funded(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            owner,
            occupancy,
        ) {
            Err(charge::FundError::Timer(error))
                if error.native::<Failure>() == Some(Failure::Busy) =>
            {
                assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(occupancy)));
                assert!(
                    clock.sample().unwrap().count() < limit,
                    "native timer failed to drain"
                );
                spin_loop();
            }
            result => return result.expect("one original Charge, Meter and Leave"),
        }
    }
}

fn check_charge(charge: &ChargeSettlement) {
    assert!(Duration::ZERO < charge.evidence.minimum);
    assert!(charge.evidence.minimum <= charge.evidence.maximum);
    assert!(charge.evidence.maximum < CEILING);
    assert_eq!(charge.excess, Duration::ZERO);
    assert_eq!(charge.spent + charge.free, QUOTA);
}

fn timer_interrupt(_: &(), mut capture: Interrupt<'_>) {
    // The IRQ owns independent material while the interrupted Window is
    // fully saved. Deliberately overwrite the same register as its Unit.
    let scratch = unsafe { (&mut *(&raw mut HANDLER_SEGMENT)).assume_init_mut() };
    assert_eq!(unsafe { scratch.run_interrupt(&mut capture) }, Some(0));
    let execution = setup::execution();
    if execution
        .dispatchers
        .funded_interrupt(execution.terminal, capture)
        .expect("original funded timer")
    {
        INTERRUPTS.fetch_add(1, Ordering::Relaxed);
    }
}

#[unsafe(naked)]
unsafe extern "C" fn handler_work(_window: *mut (), _pause: Pause, _argument: usize) -> usize {
    naked_asm!("fmv.x.d a0, f20", "li t0, 99", "fmv.d.x f20, t0", "ret",);
}

fn work(_: &mut Current) -> u64 {
    assert_eq!(ENTRIES.fetch_add(1, Ordering::Relaxed), 0);
    let clock = setup::counter().clock();
    let entry = clock.sample().unwrap().count();
    let comparator = comparison();
    assert_ne!(comparator, u64::MAX);
    FIRST_ENTRY.store(entry, Ordering::Relaxed);
    FIRST_COMPARISON.store(comparator, Ordering::Relaxed);
    let hertz = clock.frequency().get();
    let value = unsafe {
        budget_work(
            MAY_FINISH.as_ptr(),
            entry + 4 * hertz,
            hertz / 500,
            SPAN_ENTRIES.as_ptr(),
        )
    };
    assert_eq!(value, RETURNED, "original PC, registers and stack");
    value
}

fn comparison() -> u64 {
    let comparator: u64;
    unsafe { asm!("csrr {}, 0x14d", out(reg) comparator, options(nostack, nomem)) };
    comparator
}

#[unsafe(naked)]
unsafe extern "C" fn budget_work(
    finish: *const bool,
    watchdog: u64,
    dwell: u64,
    entries: *mut usize,
) -> u64 {
    naked_asm!(
        ".global limen_test_budget_begin",
        "limen_test_budget_begin:",
        "li t0, 1",
        "amoadd.d zero, t0, (a3)",
        "addi sp, sp, -16",
        "li t2, 0x13579bdf",
        "sd t2, 8(sp)",
        "li a4, 0x2468ace0",
        "csrsi sstatus, 2",
        "2: lbu t0, 0(a0)",
        "fence r, rw",
        "bnez t0, 3f",
        "rdtime t1",
        "bltu t1, a1, 2b",
        "li a0, 0",
        "j 5f",
        "3: rdtime t0",
        "csrr t3, 0x14d",
        "li t4, -1",
        "li a0, 2",
        "beq t3, t4, 5f",
        "bgeu t0, t3, 5f",
        "add a2, a2, t0",
        "4: rdtime t0",
        "bltu t0, a2, 4b",
        "li a0, 1",
        "ld t0, 8(sp)",
        "li t1, 0x13579bdf",
        "bne t0, t1, 5f",
        "bne t2, t1, 5f",
        "li t1, 0x2468ace0",
        "bne a4, t1, 5f",
        "li a0, {returned}",
        "5: csrci sstatus, 2",
        "addi sp, sp, 16",
        ".global limen_test_budget_end",
        "limen_test_budget_end:",
        "ret",
        returned = const RETURNED,
    );
}
