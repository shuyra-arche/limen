//! Fund through the actual Arm virtual comparator and original GIC reception.

use core::{
    arch::{asm, naked_asm},
    mem::MaybeUninit,
    num::NonZeroUsize,
    sync::atomic::{AtomicU8, AtomicU64, Ordering},
    time::Duration,
};
use guest::execution::Resident;
use limen_server::basis::room::PeriodRecord;
use limen_server::cross::admission;
use limen_server::cross::continuation::Current;
use limen_server::cross::continuation::ending;
use limen_server::cross::occupancy::Error as OccupancyError;
use limen_server::cross::occupancy::charge::entry as charge_entry;
use limen_server::cross::occupancy::charge::settlement as charge_settlement;
use limen_server::cross::occupancy::leave as occupancy_leave;
use limen_server::cross::park::DeadlineProgress;
use limen_server::cross::park::deadline as funded_deadlines;
use limen_server::cross::participation::funded;

use {
    limen_server::{
        basis::{
            room::Occupancy,
            sign::Sign,
            unit::{End, Lifecycle},
        },
        entry::{boot::Boot, hook::Binding},
    },
    metal::{
        boot::treaty::write,
        chrono::treaty::{LocalTiming, StopBounds, TimingBounds},
        interrupt::{
            aarch64::{
                gic::{cpu_interface::CpuInterface, redistributor::input::Ppi},
                internal::timer::{LocalTimer, VirtualTimer},
            },
            treaty::StopSource,
        },
        processor::treaty::{InstallError, Interrupt, RuntimeTrap},
    },
};

#[path = "aarch64_timer.rs"]
mod setup;

const QUOTA: Duration = Duration::from_secs(2);
const CEILING: Duration = Duration::from_millis(800);
const STOP: StopBounds = StopBounds {
    elapsed: Duration::from_millis(400),
    charged: Duration::from_millis(400),
    start: Duration::from_millis(50),
};
const RETURNED: u64 = 37;

static mut PPI: MaybeUninit<Ppi<'static, 'static>> = MaybeUninit::uninit();
static mut RECEIVER: MaybeUninit<CpuInterface<'static>> = MaybeUninit::uninit();
static mut TIMER: MaybeUninit<StopSource<LocalTimer<'static, 'static, 'static>>> =
    MaybeUninit::uninit();
static mut SIGN: MaybeUninit<Sign<'static, 1, Occupancy>> = MaybeUninit::uninit();
static mut PERIODS: [PeriodRecord; 1] = [PeriodRecord::EMPTY];
static mut EXECUTION: Option<&'static Resident> = None;
static ENTRIES: AtomicU8 = AtomicU8::new(0);
static INTERRUPTS: AtomicU8 = AtomicU8::new(0);
static FINISH: AtomicU8 = AtomicU8::new(0);
static LIMIT: AtomicU64 = AtomicU64::new(0);
static HOOK: Binding<()> = Binding::new((), interrupt);
static VECTORS: RuntimeTrap = RuntimeTrap::new(HOOK.entry());

fn interrupt(_: &(), capture: Interrupt<'_>) {
    let execution = unsafe { (&raw const EXECUTION).read() }.unwrap();
    if execution
        .dispatchers
        .funded_interrupt(execution.terminal, capture)
        .unwrap()
    {
        INTERRUPTS.fetch_add(1, Ordering::Release);
    }
}

pub fn check(boot: Boot<'_>, complete: fn() -> !) -> ! {
    setup::run(boot, None, schedule, complete)
}

fn schedule(
    setup::Prepared {
        execution,
        counter,
        description,
        receiver,
        ppi,
        distributor: _distributor,
        control,
        complete,
    }: setup::Prepared,
) -> ! {
    assert_ne!(control & (1 << 6), 0);
    // Keep both original owners and the Distributor mapping resident.
    // The original Fund is not detached at guest completion.
    let receiver = unsafe { (&mut *(&raw mut RECEIVER)).write(receiver) };
    let ppi = unsafe { (&mut *(&raw mut PPI)).write(ppi) };
    receiver.prepare_ppi(ppi).unwrap();
    let comparator = unsafe { VirtualTimer::admit(description, counter, ppi) }.unwrap();
    let timer = LocalTimer::bind(comparator, receiver)
        .unwrap_or_else(|(_, _, error)| panic!("original timer route: {error:?}"));
    let timer = unsafe { (&mut *(&raw mut TIMER)).write(StopSource::new(timer)) };
    let clock = counter.clock();
    let frequency = clock.frequency();
    let start = clock.sample().unwrap().count();
    let limit = start + 6 * frequency.get();
    LIMIT.store(limit, Ordering::Relaxed);
    // The explicit QEMU fixture profile exercises actual entry, IRQ and
    // accounting; these assumed bounds are not a physical certification.
    let timing = unsafe {
        LocalTiming::admit(
            clock,
            TimingBounds {
                minimum_hertz: frequency,
                maximum_hertz: frequency,
                count_error: 1,
                valid: 0..=limit,
            },
        )
    }
    .unwrap();
    let config = funded::FundConfig {
        opens: clock.deadline(start),
        shuts: clock.deadline(start + 4 * frequency.get()),
        quota: QUOTA,
        ceiling: CEILING,
        stop: STOP,
    };
    let sign = unsafe { (&mut *(&raw mut SIGN)).write(Sign::new(clock)) };
    let records = unsafe { &mut *(&raw mut PERIODS) };
    let owner = unsafe { funded::PreparedFund::new(timer, timing, config, sign, records) }.unwrap();
    unsafe { (&raw mut EXECUTION).write(Some(execution)) };
    unsafe { VECTORS.install() }.unwrap();
    assert_eq!(unsafe { VECTORS.install() }, Err(InstallError::Occupied));
    let owner = funded::attach_fund(&execution.room, &execution.dispatchers, owner).unwrap();

    let period = execution
        .room
        .funded_period(&execution.dispatchers, owner)
        .unwrap();
    let span =
        (&raw const limen_test_arm_fund_begin).addr()..(&raw const limen_test_arm_fund_end).addr();
    let unit = unsafe {
        limen_server::cross::founding::create_funded(
            &execution.units,
            &execution.room,
            owner,
            work,
            span,
        )
    }
    .unwrap();
    let admission = admission::submit(&execution.units, &execution.room, unit).unwrap();
    let first = charge_entry::enter_funded(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
        owner,
        sign,
    )
    .unwrap()
    .unwrap();
    assert_eq!(first.unit(), unit);
    assert_eq!(first.admission(), admission);
    assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(first)));
    assert_eq!(execution.units.lifecycle(unit), Ok(Lifecycle::Living));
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
    assert_eq!(INTERRUPTS.load(Ordering::Acquire), 1);
    assert_eq!(ENTRIES.load(Ordering::Relaxed), 1);
    let charged = charge_settlement::vacate_funded(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        owner,
        first,
    )
    .unwrap();
    assert_eq!(charged.period, period);
    assert_eq!(charged.occupancy, first);
    assert_eq!(charged.spent, charged.evidence.maximum);
    assert!(charged.evidence.maximum <= CEILING);
    assert_eq!(charged.free + charged.spent, QUOTA);
    assert_eq!(charged.excess, Duration::ZERO);

    FINISH.store(1, Ordering::Release);
    let second = charge_entry::enter_funded(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
        owner,
        sign,
    )
    .unwrap()
    .unwrap();
    assert_ne!(second, first);
    assert_eq!(second.unit(), unit);
    assert_eq!(second.admission(), admission);
    assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(second)));
    assert_eq!(execution.units.lifecycle(unit), Ok(Lifecycle::Living));
    assert!(
        charge_settlement::vacate_funded(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            owner,
            first
        )
        .is_err()
    );
    assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(second)));
    let charged_again = charge_settlement::vacate_funded(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        owner,
        second,
    )
    .unwrap();
    assert_eq!(charged_again.period, period);
    assert_eq!(charged_again.occupancy, second);
    assert_eq!(
        charged_again.spent,
        charged.spent + charged_again.evidence.maximum
    );
    assert!(charged_again.evidence.maximum <= CEILING);
    assert_eq!(charged_again.free + charged_again.spent, QUOTA);
    assert_eq!(charged_again.excess, Duration::ZERO);
    assert_eq!(ENTRIES.load(Ordering::Relaxed), 1);
    assert_eq!(execution.dispatchers.pending_leave(), Ok(None));
    ending::finish_end(&execution.units, &execution.room, unit).unwrap();
    assert_eq!(
        execution.units.reap(unit),
        Ok(End::Returned { value: RETURNED })
    );

    // Normal return does not erase the original live Arm comparison. Wait
    // for its actual receipt while the Fund is Idle, then settle recheck.
    loop {
        let progress = funded_deadlines::service_funded_deadlines(
            &execution.room,
            &execution.dispatchers,
            owner,
            sign,
            NonZeroUsize::MIN,
        )
        .unwrap();
        match progress {
            DeadlineProgress::Idle => break,
            DeadlineProgress::Recheck => (),
            DeadlineProgress::Armed | DeadlineProgress::AwaitInterrupt => {
                unsafe { wait_receipt(INTERRUPTS.as_ptr(), limit) };
            }
        }
        assert!(clock.sample().unwrap().count() < limit);
    }
    assert_eq!(INTERRUPTS.load(Ordering::Acquire), 2);
    assert_eq!(
        charge_entry::enter_funded(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
            owner,
            sign
        )
        .unwrap(),
        None
    );
    write("PASS arm-fund-stop budget-stop=1 resumed=1 charges=2 idle-receipt=1\n");
    complete()
}

unsafe extern "C" {
    static limen_test_arm_fund_begin: u8;
    static limen_test_arm_fund_end: u8;
}

fn work(current: &mut Current) -> u64 {
    assert_eq!(ENTRIES.fetch_add(1, Ordering::Relaxed), 0);
    let original = current.occupancy().unwrap();
    unsafe { budget_span(FINISH.as_ptr(), LIMIT.load(Ordering::Relaxed)) };
    assert_ne!(current.occupancy().unwrap(), original);
    RETURNED
}

#[unsafe(naked)]
unsafe extern "C" fn budget_span(finish: *const u8, limit: u64) {
    naked_asm!(
        ".global limen_test_arm_fund_begin",
        "limen_test_arm_fund_begin:",
        "msr daifclr, #2",
        "isb",
        "2: ldarb w8, [x0]",
        "cbnz w8, 3f",
        "mrs x8, CNTVCT_EL0",
        "cmp x8, x1",
        "b.lo 2b",
        "msr daifset, #2",
        "brk #0",
        "3: msr daifset, #2",
        "isb",
        ".global limen_test_arm_fund_end",
        "limen_test_arm_fund_end:",
        "ret",
    );
}

unsafe fn wait_receipt(interrupts: *const u8, limit: u64) {
    unsafe {
        asm!(
            "msr daifclr, #2",
            "isb",
            "2: ldarb w8, [{interrupts}]",
            "cmp w8, #2",
            "b.hs 3f",
            "mrs x8, CNTVCT_EL0",
            "cmp x8, {limit}",
            "b.lo 2b",
            "3: msr daifset, #2",
            "isb",
            interrupts = in(reg) interrupts,
            limit = in(reg) limit,
            out("x8") _,
            options(nostack),
        );
    }
}
